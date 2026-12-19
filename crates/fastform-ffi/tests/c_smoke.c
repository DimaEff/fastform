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
/* `ErrorCode::InvalidArgument`. */
#define FF_INVALID_ARGUMENT 2
/* `ErrorCode::Conflict`. */
#define FF_CONFLICT 9
/* `ErrorCode::Protocol`. */
#define FF_PROTOCOL 13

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

    if (ff_api_version() != 2) {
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

    /*
     * Edit ABI: diagnostic change_set bytes are not an apply path. Applying
     * them directly bumps the generation, so the following commit is
     * Conflict; a repeated commit is Protocol; cancel consumes the handle.
     */
    FfObjId edit_id = {1u, 2u};
    FfTransform move = {0};
    move.kind = 0u; /* translate */
    move.dx = 5.0f;
    move.dy = 0.0f;
    FfEdit *edit = NULL;
    status = ff_edit_transform(doc, &edit_id, 1, &move, &edit);
    if (status != 0 || edit == NULL) {
        return fail("edit_transform", status);
    }
    size_t edit_needed = 0;
    status = ff_edit_change_set(edit, NULL, 0, &edit_needed);
    if (status != FF_BUFFER_FULL || edit_needed == 0) {
        return fail("edit_change_set(size query)", status);
    }
    uint8_t *edit_cs = malloc(edit_needed);
    if (edit_cs == NULL) {
        return 1;
    }
    size_t edit_written = 0;
    status = ff_edit_change_set(edit, edit_cs, edit_needed, &edit_written);
    if (status != 0 || edit_written != edit_needed) {
        free(edit_cs);
        return fail("edit_change_set", status);
    }
    status = ff_doc_apply(doc, edit_cs, edit_written);
    free(edit_cs);
    if (status != 0) {
        return fail("doc_apply(edit diagnostics)", status);
    }
    status = ff_edit_commit(edit);
    if (status != FF_CONFLICT) {
        return fail("edit_commit(stale)", status);
    }
    status = ff_edit_commit(edit);
    if (status != FF_PROTOCOL) {
        return fail("edit_commit(double)", status);
    }
    ff_edit_cancel(edit);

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

    /* T0 path: a fresh document, one stroke, the scene, undo and redo. */
    uint8_t document_id[16] = {0};
    document_id[0] = 0x42u;
    FfDoc *fresh = NULL;
    status = ff_doc_new(document_id, 1, 1, 2, &fresh);
    if (status != 0 || fresh == NULL) {
        return fail("doc_new", status);
    }

    /* A bad brush parameter is a code, not a crash. */
    FfBrushParams bad_params = {0.0f, 1.0f, 0xFF000000u, 0u};
    FfStroke *bad_stroke = NULL;
    status = ff_stroke_begin(&bad_params, NULL, 0, 1u, &bad_stroke);
    if (status != FF_INVALID_ARGUMENT || bad_stroke != NULL) {
        return fail("stroke_begin(zero size)", status);
    }

    FfBrushParams params = {4.0f, 1.0f, 0xFF000000u, 0u};
    FfStroke *stroke = NULL;
    status = ff_stroke_begin(&params, NULL, 0, 42u, &stroke);
    if (status != 0 || stroke == NULL) {
        return fail("stroke_begin", status);
    }

    FfSample samples[2] = {
        {10.0f, 10.0f, 0.5f, 0.0f, 0.0f, 0.0f, (uint64_t)1000},
        {40.0f, 40.0f, 1.0f, 0.0f, 0.0f, 0.0f, (uint64_t)2000},
    };
    status = ff_stroke_push(stroke, samples, 2);
    if (status != 0) {
        return fail("stroke_push", status);
    }
    status = ff_stroke_flush(stroke);
    if (status != 0) {
        return fail("stroke_flush", status);
    }

    FfGeometryView active;
    memset(&active, 0, sizeof active);
    status = ff_stroke_geometry(stroke, &active);
    if (status != 0 || active.vertex_count == 0 || active.index_count == 0 ||
        active.batch_count != 1) {
        return fail("stroke_geometry", status);
    }
    if (ff_stroke_last_push_ns(stroke) == 0) {
        fprintf(stderr, "push duration was not measured\n");
        return 1;
    }

    /* Keep the active geometry: the scene must rebuild the same bytes. */
    size_t active_vertices_size = active.vertex_count * sizeof(FfVertex);
    size_t active_indices_size = active.index_count * sizeof(uint32_t);
    FfVertex *active_vertices = malloc(active_vertices_size);
    uint32_t *active_indices = malloc(active_indices_size);
    if (active_vertices == NULL || active_indices == NULL) {
        return 1;
    }
    memcpy(active_vertices, active.vertices, active_vertices_size);
    memcpy(active_indices, active.indices, active_indices_size);

    /* The change set is built once; an undersized buffer only reports the size. */
    size_t cs_needed = 0;
    status = ff_stroke_finish(fresh, stroke, NULL, 0, &cs_needed);
    if (status != FF_BUFFER_FULL || cs_needed == 0) {
        return fail("stroke_finish(size query)", status);
    }
    uint8_t *cs = malloc(cs_needed);
    if (cs == NULL) {
        return 1;
    }
    size_t cs_written = 0;
    status = ff_stroke_finish(fresh, stroke, cs, cs_needed, &cs_written);
    if (status != 0 || cs_written != cs_needed) {
        return fail("stroke_finish", status);
    }
    status = ff_doc_apply(fresh, cs, cs_written);
    if (status != 0 || ff_doc_object_count(fresh) != 1) {
        return fail("doc_apply(stroke)", status);
    }
    free(cs);

    float viewport[4] = {0.0f, 0.0f, 1000.0f, 1000.0f};
    FfGeometryView scene;
    memset(&scene, 0, sizeof scene);
    status = ff_scene_build(fresh, viewport, &scene);
    if (status != 0 || scene.vertex_count != active.vertex_count ||
        scene.index_count != active.index_count || scene.batch_count != 1) {
        return fail("scene_build", status);
    }
    if (memcmp(scene.vertices, active_vertices, active_vertices_size) != 0 ||
        memcmp(scene.indices, active_indices, active_indices_size) != 0) {
        fprintf(stderr, "scene geometry differs from the active stroke\n");
        return 1;
    }

    size_t count = 0;
    status = ff_doc_query(fresh, viewport, NULL, 0, &count);
    if (status != FF_BUFFER_FULL || count != 1) {
        return fail("doc_query(size query)", status);
    }
    FfObjId ids[2];
    status = ff_doc_query(fresh, viewport, ids, 2, &count);
    if (status != 0 || count != 1 || ids[0].actor != 1 || ids[0].counter < 2) {
        return fail("doc_query", status);
    }

    status = ff_doc_undo(fresh);
    if (status != 0 || ff_doc_object_count(fresh) != 0) {
        return fail("doc_undo(stroke)", status);
    }
    status = ff_doc_redo(fresh);
    if (status != 0 || ff_doc_object_count(fresh) != 1) {
        return fail("doc_redo(stroke)", status);
    }
    ff_scene_invalidate(fresh);

    /*
     * Tool ABI: one borrowed-document session per doc. While a session is
     * active every mutation path answers Protocol, the eraser end size query
     * keeps the handle and is stable, and cancel consumes the handle.
     */
    FfToolParams tool_params = {0u, 0u, 0.0f, 0u};
    FfTool *tool = NULL;
    status = ff_tool_begin(fresh, FF_TOOL_ERASER, &tool_params, &tool);
    if (status != 0 || tool == NULL) {
        return fail("tool_begin", status);
    }
    FfTool *second_tool = NULL;
    status = ff_tool_begin(fresh, FF_TOOL_SELECTION, &tool_params, &second_tool);
    if (status != FF_PROTOCOL || second_tool != NULL) {
        return fail("tool_begin(second)", status);
    }
    status = ff_doc_apply(fresh, changeset, changeset_len);
    if (status != FF_PROTOCOL) {
        return fail("doc_apply(during tool)", status);
    }
    size_t tool_needed = 0;
    status = ff_tool_end(tool, NULL, 0, &tool_needed, NULL);
    if (status != FF_BUFFER_FULL || tool_needed == 0) {
        return fail("tool_end(size query)", status);
    }
    size_t tool_needed2 = 0;
    status = ff_tool_end(tool, NULL, 0, &tool_needed2, NULL);
    if (status != FF_BUFFER_FULL || tool_needed2 != tool_needed) {
        return fail("tool_end(size query repeat)", status);
    }
    if (ff_tool_geometry(NULL, NULL) != FF_INVALID_ARGUMENT) {
        return fail("tool_geometry(null)", FF_INVALID_ARGUMENT);
    }
    ff_tool_cancel(tool);
    ff_tool_cancel(tool);
    ff_tool_cancel(NULL);
    status = ff_doc_undo(fresh);
    if (status != 0 || ff_doc_object_count(fresh) != 0) {
        return fail("doc_undo(after tool)", status);
    }
    status = ff_doc_redo(fresh);
    if (status != 0 || ff_doc_object_count(fresh) != 1) {
        return fail("doc_redo(after tool)", status);
    }

    free(active_vertices);
    free(active_indices);
    ff_stroke_abort(stroke);
    ff_stroke_free(stroke);
    ff_stroke_free(NULL);
    ff_doc_free(fresh);

    ff_doc_free(doc);
    ff_doc_free(NULL);
    free(changeset);
    return 0;
}
