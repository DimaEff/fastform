/*
 * C smoke test for the `fastform-ffi` ABI.
 *
 * The Rust harness writes two fixtures and passes their paths:
 *   argv[1]  a valid `.fastform` container with one object
 *   argv[2]  a valid empty CBOR change set for that document
 *
 * The program must exit 0. It exercises creation, reads, saving (including
 * the BufferFull contract), an empty change set, undo/redo, and error paths.
 */

#include "fastform.h"

#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

/* `ErrorCode::BufferFull` (design/45 §11.2). */
#define FF_BUFFER_FULL 11
/* `ErrorCode::Malformed`. */
#define FF_MALFORMED 10

static int fail(const char *what, FfStatus status) {
    fprintf(stderr, "%s: status %d (%s)\n", what, status, ff_status_key(status));
    return 1;
}

static uint8_t *read_all(const char *path, size_t *length) {
    FILE *file = fopen(path, "rb");
    if (file == NULL) {
        fprintf(stderr, "cannot open %s\n", path);
        return NULL;
    }
    if (fseek(file, 0, SEEK_END) != 0) {
        fclose(file);
        return NULL;
    }
    long size = ftell(file);
    if (size < 0 || fseek(file, 0, SEEK_SET) != 0) {
        fclose(file);
        return NULL;
    }
    size_t capacity = (size_t)size == 0 ? 1 : (size_t)size;
    uint8_t *bytes = malloc(capacity);
    if (bytes == NULL) {
        fclose(file);
        return NULL;
    }
    size_t read = fread(bytes, 1, (size_t)size, file);
    fclose(file);
    if (read != (size_t)size) {
        free(bytes);
        return NULL;
    }
    *length = read;
    return bytes;
}

int main(int argc, char **argv) {
    if (argc != 3) {
        fprintf(stderr, "usage: %s <container> <empty-changeset>\n", argv[0]);
        return 2;
    }

    if (ff_api_version() != 1) {
        fprintf(stderr, "unexpected api version %u\n", ff_api_version());
        return 1;
    }
    if (strcmp(ff_status_key(0), "") != 0) {
        return fail("status_key(Ok)", 0);
    }
    if (strcmp(ff_status_key(FF_BUFFER_FULL), "error.buffer_full") != 0) {
        return fail("status_key(BufferFull)", FF_BUFFER_FULL);
    }

    size_t container_len = 0;
    uint8_t *container = read_all(argv[1], &container_len);
    if (container == NULL) {
        return 1;
    }
    size_t changeset_len = 0;
    uint8_t *changeset = read_all(argv[2], &changeset_len);
    if (changeset == NULL) {
        free(container);
        return 1;
    }

    FfDoc *doc = NULL;
    FfStatus status = ff_doc_create(container, container_len, &doc);
    free(container);
    if (status != 0 || doc == NULL) {
        free(changeset);
        return fail("doc_create", status);
    }

    if (ff_doc_generation(doc) != 5) {
        fprintf(stderr, "unexpected generation %llu\n",
                (unsigned long long)ff_doc_generation(doc));
        return 1;
    }
    if (ff_doc_object_count(doc) != 1) {
        fprintf(stderr, "unexpected object count %llu\n",
                (unsigned long long)ff_doc_object_count(doc));
        return 1;
    }

    float bounds[4] = {-1.0f, -1.0f, -1.0f, -1.0f};
    status = ff_doc_bounds(doc, bounds);
    if (status != 0 || bounds[0] != 0.0f || bounds[1] != 0.0f || bounds[2] != 10.0f ||
        bounds[3] != 20.0f) {
        return fail("doc_bounds", status);
    }

    /* Size query: a null buffer reports BufferFull and the required size. */
    size_t needed = 0;
    status = ff_doc_save(doc, NULL, 0, &needed);
    if (status != FF_BUFFER_FULL || needed == 0) {
        return fail("doc_save(size query)", status);
    }

    uint8_t *saved = malloc(needed);
    if (saved == NULL) {
        ff_doc_free(doc);
        free(changeset);
        return 1;
    }
    size_t written = 0;
    status = ff_doc_save(doc, saved, needed, &written);
    if (status != 0 || written != needed) {
        free(saved);
        ff_doc_free(doc);
        free(changeset);
        return fail("doc_save", status);
    }

    /* The saved container must decode again. */
    FfDoc *reloaded = NULL;
    status = ff_doc_create(saved, written, &reloaded);
    if (status != 0 || reloaded == NULL || ff_doc_object_count(reloaded) != 1) {
        free(saved);
        ff_doc_free(doc);
        free(changeset);
        return fail("doc_create(saved)", status);
    }
    ff_doc_free(reloaded);
    free(saved);

    /* A small buffer stays untouched and only reports the size. */
    uint8_t tiny[4] = {0xAAu, 0xAAu, 0xAAu, 0xAAu};
    needed = 0;
    status = ff_doc_save(doc, tiny, sizeof tiny, &needed);
    if (status != FF_BUFFER_FULL || needed <= sizeof tiny || tiny[0] != 0xAAu ||
        tiny[1] != 0xAAu || tiny[2] != 0xAAu || tiny[3] != 0xAAu) {
        return fail("doc_save(small buffer)", status);
    }

    /* An empty change set is a no-op: generation stays the same. */
    status = ff_doc_apply(doc, changeset, changeset_len);
    if (status != 0) {
        return fail("doc_apply(empty)", status);
    }
    if (ff_doc_generation(doc) != 5) {
        fprintf(stderr, "empty change set changed the generation\n");
        return 1;
    }
    status = ff_doc_undo(doc);
    if (status != 0) {
        return fail("doc_undo", status);
    }
    status = ff_doc_redo(doc);
    if (status != 0) {
        return fail("doc_redo", status);
    }

    /* Invalid input is a code, never a crash. */
    const uint8_t junk[4] = {0x00u, 0x01u, 0x02u, 0x03u};
    FfDoc *bad = NULL;
    status = ff_doc_create(junk, sizeof junk, &bad);
    if (status != FF_MALFORMED || bad != NULL) {
        return fail("doc_create(junk)", status);
    }
    status = ff_doc_apply(doc, junk, sizeof junk);
    if (status != FF_MALFORMED) {
        return fail("doc_apply(junk)", status);
    }

    /* Null numeric handles report zero. */
    if (ff_doc_generation(NULL) != 0 || ff_doc_object_count(NULL) != 0) {
        fprintf(stderr, "null handle did not report zero\n");
        return 1;
    }

    ff_doc_free(doc);
    ff_doc_free(NULL);
    free(changeset);
    return 0;
}
