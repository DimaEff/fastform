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
/* `ErrorCode::NotFound`. */
#define FF_NOT_FOUND 8
/* `ErrorCode::LimitExceeded`. */
#define FF_LIMIT_EXCEEDED 4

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

    if (ff_api_version() != 3) {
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
    size_t edit_needed_again = 0;
    status = ff_edit_change_set(edit, NULL, 0, &edit_needed_again);
    if (status != FF_BUFFER_FULL || edit_needed_again != edit_needed) {
        return fail("edit_change_set(size query repeat)", status);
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

    /*
     * Scene v2, dirty ranges and the selection sub-frame: one drawn item,
     * a structural dirty report, a borrowed selection view, and a missing
     * resource is NotFound rather than an error.
     */
    FfSceneView scene_v2;
    memset(&scene_v2, 0, sizeof scene_v2);
    status = ff_scene_build_v2(fresh, viewport, &scene_v2);
    if (status != 0 || scene_v2.item_count != 1 || scene_v2.items[0].kind != 0 ||
        scene_v2.items[0].texture_index != UINT32_MAX ||
        scene_v2.items[0].vertex_count != active.vertex_count ||
        scene_v2.full_rebuild != 1) {
        return fail("scene_build_v2", status);
    }
    size_t dirty_count = 0;
    uint32_t full_rebuild = 0;
    status = ff_scene_dirty(fresh, 0, NULL, 0, &dirty_count, &full_rebuild);
    if (status != FF_BUFFER_FULL || dirty_count == 0 || full_rebuild != 1) {
        return fail("scene_dirty(size query)", status);
    }
    FfObjId dirty_ids[2];
    dirty_count = 0;
    full_rebuild = 0;
    status = ff_scene_dirty(fresh, 0, dirty_ids, 2, &dirty_count, &full_rebuild);
    if (status != 0 || dirty_count == 0 || dirty_count > 2 || full_rebuild != 1 ||
        dirty_ids[dirty_count - 1].actor != 1 || dirty_ids[dirty_count - 1].counter < 2) {
        return fail("scene_dirty", status);
    }
    FfSceneView selection;
    memset(&selection, 0, sizeof selection);
    status = ff_scene_build_selection(fresh, ids, 1, &selection);
    if (status != 0 || selection.item_count != 1 || selection.vertex_count != active.vertex_count ||
        selection.items[0].object_id.actor != 1 || selection.items[0].object_id.counter < 2) {
        return fail("scene_build_selection", status);
    }
    const uint8_t missing_resource[32] = {0};
    FfResourceMeta resource_meta;
    memset(&resource_meta, 0, sizeof resource_meta);
    status = ff_resource_meta(fresh, missing_resource, &resource_meta);
    if (status != FF_NOT_FOUND) {
        return fail("resource_meta(missing)", status);
    }
    uint8_t resource_bytes[8];
    size_t resource_written = 0;
    status = ff_resource_read(fresh, missing_resource, 0, resource_bytes,
                              sizeof resource_bytes, &resource_written);
    if (status != FF_NOT_FOUND || resource_written != 0) {
        return fail("resource_read(missing)", status);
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

    /*
     * Tool ABI success path: the eraser preview borrows hit ids, its end
     * size query is stable and retries into one change set; apply + undo
     * restores the stroke.
     */
    FfToolParams eraser_params = {0u, 0u, 0.0f, 0u};
    FfTool *eraser = NULL;
    status = ff_tool_begin(fresh, FF_TOOL_ERASER, &eraser_params, &eraser);
    if (status != 0 || eraser == NULL) {
        return fail("tool_begin(eraser success)", status);
    }
    FfSample erase_samples[1] = {
        {10.0f, 10.0f, 1.0f, 0.0f, 0.0f, 0.0f, (uint64_t)3000},
    };
    FfToolPreview preview;
    memset(&preview, 0, sizeof preview);
    status = ff_tool_update(eraser, erase_samples, 1, &preview);
    if (status != 0 || preview.valid != 1 || preview.hit_count == 0) {
        ff_tool_cancel(eraser);
        return fail("tool_update(eraser success)", status);
    }
    size_t erase_needed = 0;
    status = ff_tool_end(eraser, NULL, 0, &erase_needed, NULL);
    if (status != FF_BUFFER_FULL || erase_needed == 0) {
        ff_tool_cancel(eraser);
        return fail("tool_end(eraser size query)", status);
    }
    size_t erase_needed_again = 0;
    status = ff_tool_end(eraser, NULL, 0, &erase_needed_again, NULL);
    if (status != FF_BUFFER_FULL || erase_needed_again != erase_needed) {
        ff_tool_cancel(eraser);
        return fail("tool_end(eraser size query repeat)", status);
    }
    uint8_t *erase_cs = malloc(erase_needed);
    if (erase_cs == NULL) {
        ff_tool_cancel(eraser);
        return 1;
    }
    size_t erase_written = 0;
    status = ff_tool_end(eraser, erase_cs, erase_needed, &erase_written, NULL);
    if (status != 0 || erase_written != erase_needed) {
        free(erase_cs);
        return fail("tool_end(eraser retry)", status);
    }
    status = ff_doc_apply(fresh, erase_cs, erase_written);
    free(erase_cs);
    if (status != 0 || ff_doc_object_count(fresh) != 0) {
        return fail("doc_apply(eraser)", status);
    }
    status = ff_doc_undo(fresh);
    if (status != 0 || ff_doc_object_count(fresh) != 1) {
        return fail("doc_undo(eraser)", status);
    }

    /*
     * Brush ABI: list, metadata, name/schema/defaults size queries, unknown
     * brush NotFound and the typed builder (schema-validated keys, canonical
     * CBOR extra, BufferFull without writing out_common, defaults reset).
     */
    size_t brush_count = 0;
    status = ff_brush_list(NULL, 0, &brush_count);
    if (status != FF_BUFFER_FULL || brush_count == 0 || brush_count > 4) {
        return fail("brush_list(size query)", status);
    }
    FfBrushId brushes[4];
    memset(brushes, 0, sizeof brushes);
    size_t brush_filled = 0;
    status = ff_brush_list(brushes, brush_count, &brush_filled);
    if (status != 0 || brush_filled != brush_count) {
        return fail("brush_list", status);
    }
    FfBrushId pencil = brushes[0];
    FfBrushInfo brush_info;
    memset(&brush_info, 0, sizeof brush_info);
    status = ff_brush_info(&pencil, &brush_info);
    if (status != 0 || brush_info.name_len == 0 || brush_info.schema_len == 0 ||
        brush_info.defaults_len == 0 || brush_info.api_level != 1 ||
        (brush_info.capabilities &
         (FF_BRUSH_SIZE | FF_BRUSH_OPACITY | FF_BRUSH_COLOR)) !=
            (FF_BRUSH_SIZE | FF_BRUSH_OPACITY | FF_BRUSH_COLOR) ||
        !(brush_info.default_size > 0.0f) || !(brush_info.default_opacity > 0.0f) ||
        brush_info.default_color == 0) {
        return fail("brush_info", status);
    }
    size_t brush_name_needed = 0;
    status = ff_brush_name(&pencil, NULL, 0, &brush_name_needed);
    if (status != FF_BUFFER_FULL || brush_name_needed != brush_info.name_len) {
        return fail("brush_name(size query)", status);
    }
    uint8_t *brush_name = malloc(brush_name_needed);
    if (brush_name == NULL) {
        return 1;
    }
    size_t brush_name_written = 0;
    status = ff_brush_name(&pencil, brush_name, brush_name_needed, &brush_name_written);
    if (status != 0 || brush_name_written != brush_name_needed) {
        free(brush_name);
        return fail("brush_name", status);
    }
    free(brush_name);
    size_t schema_needed = 0;
    status = ff_brush_params_schema(&pencil, NULL, 0, &schema_needed);
    if (status != FF_BUFFER_FULL || schema_needed != brush_info.schema_len) {
        return fail("brush_params_schema(size query)", status);
    }
    size_t defaults_needed = 0;
    status = ff_brush_defaults(&pencil, NULL, 0, &defaults_needed);
    if (status != FF_BUFFER_FULL || defaults_needed != brush_info.defaults_len) {
        return fail("brush_defaults(size query)", status);
    }
    uint8_t *defaults_bytes = malloc(defaults_needed);
    if (defaults_bytes == NULL) {
        return 1;
    }
    size_t defaults_written = 0;
    status = ff_brush_defaults(&pencil, defaults_bytes, defaults_needed, &defaults_written);
    if (status != 0 || defaults_written != defaults_needed) {
        free(defaults_bytes);
        return fail("brush_defaults", status);
    }
    FfBrushId unknown = {0};
    const char *unknown_name = "com.fastform.brush.unknown";
    size_t unknown_len = strlen(unknown_name);
    memcpy(unknown.id, unknown_name, unknown_len);
    unknown.id_len = (uint32_t)unknown_len;
    unknown.version = brush_info.id.version;
    FfBrushInfo unknown_info;
    memset(&unknown_info, 0, sizeof unknown_info);
    status = ff_brush_info(&unknown, &unknown_info);
    if (status != FF_NOT_FOUND || unknown_info.name_len != 0) {
        return fail("brush_info(unknown)", status);
    }
    FfBrushParamsBuilder *builder = NULL;
    status = ff_brush_params_new(&pencil, &builder);
    if (status != 0 || builder == NULL) {
        return fail("brush_params_new", status);
    }
    if (ff_brush_params_set_size(builder, 6.0f) != 0 ||
        ff_brush_params_set_opacity(builder, 0.5f) != 0 ||
        ff_brush_params_set_color(builder, 0xFF1C1815u) != 0) {
        return fail("brush_params_set_common", 0);
    }
    status = ff_brush_params_set_f32(builder, (const uint8_t *)"unknown_key", 11, 1.0f);
    if (status != FF_INVALID_ARGUMENT) {
        return fail("brush_params_set_f32(unknown key)", status);
    }
    status = ff_brush_params_set_f32(builder, (const uint8_t *)"w_min_ratio", 11, 0.25f);
    if (status != 0) {
        return fail("brush_params_set_f32", status);
    }
    FfBrushParams brush_common;
    memset(&brush_common, 0xA5, sizeof brush_common);
    FfBrushParams brush_sentinel = brush_common;
    size_t extra_needed = 0;
    status = ff_brush_params_finish(builder, &brush_common, NULL, 0, &extra_needed);
    if (status != FF_BUFFER_FULL || extra_needed == 0 ||
        memcmp(&brush_common, &brush_sentinel, sizeof brush_common) != 0) {
        return fail("brush_params_finish(size query)", status);
    }
    size_t extra_needed_again = 0;
    status = ff_brush_params_finish(builder, &brush_common, NULL, 0, &extra_needed_again);
    if (status != FF_BUFFER_FULL || extra_needed_again != extra_needed ||
        memcmp(&brush_common, &brush_sentinel, sizeof brush_common) != 0) {
        return fail("brush_params_finish(size query repeat)", status);
    }
    uint8_t small_extra[2] = {0xAAu, 0xAAu};
    status = ff_brush_params_finish(builder, &brush_common, small_extra, sizeof small_extra,
                                    &extra_needed);
    if (status != FF_BUFFER_FULL || small_extra[0] != 0xAAu || small_extra[1] != 0xAAu ||
        memcmp(&brush_common, &brush_sentinel, sizeof brush_common) != 0) {
        return fail("brush_params_finish(small buffer)", status);
    }
    uint8_t *extra = malloc(extra_needed);
    if (extra == NULL) {
        return 1;
    }
    size_t extra_written = 0;
    status = ff_brush_params_finish(builder, &brush_common, extra, extra_needed, &extra_written);
    if (status != 0 || extra_written != extra_needed || brush_common.size != 6.0f ||
        brush_common.opacity != 0.5f || brush_common.color != 0xFF1C1815u ||
        brush_common.reserved != 0) {
        free(extra);
        return fail("brush_params_finish", status);
    }
    free(extra);
    status = ff_brush_params_defaults(builder);
    if (status != 0) {
        return fail("brush_params_defaults", status);
    }
    size_t reset_needed = 0;
    status = ff_brush_params_finish(builder, &brush_common, NULL, 0, &reset_needed);
    if (status != FF_BUFFER_FULL || reset_needed != defaults_needed) {
        return fail("brush_params_defaults(finish size query)", status);
    }
    uint8_t *reset_extra = malloc(reset_needed);
    if (reset_extra == NULL) {
        free(defaults_bytes);
        return 1;
    }
    size_t reset_written = 0;
    status = ff_brush_params_finish(builder, &brush_common, reset_extra, reset_needed,
                                    &reset_written);
    if (status != 0 || reset_written != defaults_needed ||
        memcmp(reset_extra, defaults_bytes, defaults_needed) != 0) {
        free(reset_extra);
        free(defaults_bytes);
        return fail("brush_params_defaults(finish)", status);
    }
    free(reset_extra);
    free(defaults_bytes);
    status = ff_brush_params_finish(builder, NULL, small_extra, sizeof small_extra, &extra_needed);
    if (status != FF_INVALID_ARGUMENT) {
        return fail("brush_params_finish(null common)", status);
    }
    ff_brush_params_free(builder);
    ff_brush_params_free(NULL);
    FfBrushParamsBuilder *empty_builder = NULL;
    status = ff_brush_params_new(&pencil, &empty_builder);
    if (status != 0 || empty_builder == NULL) {
        return fail("brush_params_new(empty)", status);
    }
    size_t empty_written = 1;
    status = ff_brush_params_finish(empty_builder, &brush_common, NULL, 0, &empty_written);
    if (status != 0 || empty_written != 0 || brush_common.size != brush_info.default_size ||
        brush_common.opacity != brush_info.default_opacity ||
        brush_common.color != brush_info.default_color || brush_common.reserved != 0) {
        return fail("brush_params_finish(empty extra)", status);
    }
    ff_brush_params_free(empty_builder);

    /*
     * M5 ABI v3: style read, restyle, brush params load, the pixel tool v2
     * session, resource-add and the Image/Embedded insert edits.
     */
    FfObjId restyle_id = ids[0];
    FfStrokeStyleView style_view;
    memset(&style_view, 0, sizeof style_view);
    size_t style_extra_written = 0;
    status = ff_doc_stroke_style(fresh, restyle_id, &style_view, NULL, 0,
                                 &style_extra_written);
    if (status != 0 || style_view.struct_version != 1 || style_view.size != 4.0f ||
        style_view.opacity != 1.0f || style_view.color != 0xFF000000u ||
        style_view.extra_len != 0 || style_view.reserved != 0 ||
        style_extra_written != 0) {
        return fail("doc_stroke_style", status);
    }
    FfStrokeStyleView missing_style_view;
    memset(&missing_style_view, 0, sizeof missing_style_view);
    FfObjId missing_stroke_id = {1u, 999u};
    status = ff_doc_stroke_style(fresh, missing_stroke_id, &missing_style_view, NULL, 0,
                                 &style_extra_written);
    if (status != FF_NOT_FOUND) {
        return fail("doc_stroke_style(missing)", status);
    }
    status = ff_doc_stroke_style(fresh, restyle_id, &style_view, NULL, 4,
                                 &style_extra_written);
    if (status != FF_INVALID_ARGUMENT) {
        return fail("doc_stroke_style(null buffer with cap)", status);
    }

    FfStrokeStyle restyle_style;
    memset(&restyle_style, 0, sizeof restyle_style);
    restyle_style.struct_version = 1u;
    restyle_style.size = 8.0f;
    restyle_style.opacity = 0.5f;
    restyle_style.color = 0xFF336699u;
    FfEdit *restyle_edit = NULL;
    status = ff_edit_restyle(fresh, &restyle_id, 1, &restyle_style, &restyle_edit);
    if (status != 0 || restyle_edit == NULL) {
        return fail("edit_restyle", status);
    }
    status = ff_edit_commit(restyle_edit);
    if (status != 0) {
        return fail("edit_restyle(commit)", status);
    }
    status = ff_doc_stroke_style(fresh, restyle_id, &style_view, NULL, 0,
                                 &style_extra_written);
    if (status != 0 || style_view.size != 8.0f || style_view.opacity != 0.5f ||
        style_view.color != 0xFF336699u || style_view.reserved != 0) {
        return fail("doc_stroke_style(restyled)", status);
    }
    FfStrokeStyle bad_style = restyle_style;
    bad_style.struct_version = 2u;
    FfEdit *bad_restyle_edit = NULL;
    status = ff_edit_restyle(fresh, &restyle_id, 1, &bad_style, &bad_restyle_edit);
    if (status != FF_INVALID_ARGUMENT || bad_restyle_edit != NULL) {
        return fail("edit_restyle(bad version)", status);
    }

    FfBrushParamsBuilder *loaded_builder = NULL;
    status = ff_brush_params_load(&pencil, NULL, 0, &loaded_builder);
    if (status != 0 || loaded_builder == NULL) {
        return fail("brush_params_load", status);
    }
    size_t loaded_written = 1;
    status = ff_brush_params_finish(loaded_builder, &brush_common, NULL, 0, &loaded_written);
    if (status != 0 || loaded_written != 0) {
        ff_brush_params_free(loaded_builder);
        return fail("brush_params_load(empty finish)", status);
    }
    ff_brush_params_free(loaded_builder);
    const uint8_t bad_extra[1] = {0x00u};
    FfBrushParamsBuilder *bad_loaded_builder = NULL;
    status = ff_brush_params_load(&pencil, bad_extra, sizeof bad_extra, &bad_loaded_builder);
    if (status != FF_INVALID_ARGUMENT || bad_loaded_builder != NULL) {
        return fail("brush_params_load(bad extra)", status);
    }

    /*
     * Pixel tool v2: a valid mask session blocks resource-add, previews hits,
     * keeps the handle on an end size query, and cancel consumes it. Invalid
     * v2 params and a version mismatch are rejected.
     */
    FfToolParamsV2 pixel_params;
    memset(&pixel_params, 0, sizeof pixel_params);
    pixel_params.struct_version = 1u;
    pixel_params.eraser_mode = 2u; /* mask */
    pixel_params.eraser_strength = 1.0f;
    pixel_params.eraser_radius = 8.0f;
    FfTool *pixel_tool = NULL;
    status = ff_tool_begin_v2(fresh, FF_TOOL_ERASER, &pixel_params, &pixel_tool);
    if (status != 0 || pixel_tool == NULL) {
        return fail("tool_begin_v2", status);
    }
    FfResourceAdd *blocked_writer = NULL;
    status = ff_resource_add_begin(fresh, (const uint8_t *)"image/png", 9, 4,
                                   &blocked_writer);
    if (status != FF_PROTOCOL || blocked_writer != NULL) {
        ff_tool_cancel(pixel_tool);
        return fail("resource_add_begin(during tool)", status);
    }
    FfToolPreview pixel_preview;
    memset(&pixel_preview, 0, sizeof pixel_preview);
    status = ff_tool_update(pixel_tool, erase_samples, 1, &pixel_preview);
    if (status != 0 || pixel_preview.valid != 1 || pixel_preview.hit_count == 0) {
        ff_tool_cancel(pixel_tool);
        return fail("tool_update(pixel v2)", status);
    }
    size_t pixel_needed = 0;
    status = ff_tool_end(pixel_tool, NULL, 0, &pixel_needed, NULL);
    if (status != FF_BUFFER_FULL || pixel_needed == 0) {
        ff_tool_cancel(pixel_tool);
        return fail("tool_end(pixel v2 size query)", status);
    }
    ff_tool_cancel(pixel_tool);
    FfToolParamsV2 bad_v2 = pixel_params;
    bad_v2.struct_version = 2u;
    FfTool *bad_pixel_tool = NULL;
    status = ff_tool_begin_v2(fresh, FF_TOOL_ERASER, &bad_v2, &bad_pixel_tool);
    if (status != FF_INVALID_ARGUMENT || bad_pixel_tool != NULL) {
        return fail("tool_begin_v2(bad version)", status);
    }

    /*
     * Resource-add: argument checks, the writer state machine, a successful
     * upload with metadata/read-back, and idempotent duplicate upload.
     */
    FfResourceAdd *bad_writer = NULL;
    status = ff_resource_add_begin(fresh, (const uint8_t *)"bad", 3, 4, &bad_writer);
    if (status != FF_INVALID_ARGUMENT || bad_writer != NULL) {
        return fail("resource_add_begin(bad media)", status);
    }
    status = ff_resource_add_begin(fresh, (const uint8_t *)"image/png", 9, 0, &bad_writer);
    if (status != FF_INVALID_ARGUMENT || bad_writer != NULL) {
        return fail("resource_add_begin(zero size)", status);
    }
    status = ff_resource_add_begin(fresh, (const uint8_t *)"image/png", 9,
                                   (uint64_t)1u << 40, &bad_writer);
    if (status != FF_LIMIT_EXCEEDED || bad_writer != NULL) {
        return fail("resource_add_begin(oversize)", status);
    }
    FfResourceAdd *overflow = NULL;
    status = ff_resource_add_begin(fresh, (const uint8_t *)"image/png", 9, 2, &overflow);
    if (status != 0 || overflow == NULL) {
        return fail("resource_add_begin(overflow fixture)", status);
    }
    const uint8_t image_bytes[4] = {0x89u, 0x50u, 0x4Eu, 0x47u};
    status = ff_resource_add_write(overflow, image_bytes, sizeof image_bytes);
    if (status != FF_LIMIT_EXCEEDED) {
        ff_resource_add_abort(overflow);
        return fail("resource_add_write(overflow)", status);
    }
    status = ff_resource_add_write(overflow, image_bytes, 0);
    if (status != FF_PROTOCOL) {
        ff_resource_add_abort(overflow);
        return fail("resource_add_write(failed writer)", status);
    }
    uint8_t overflow_id[32];
    memset(overflow_id, 0xEE, sizeof overflow_id);
    status = ff_resource_add_finish(overflow, overflow_id);
    if (status != FF_PROTOCOL || overflow_id[0] != 0xEEu) {
        return fail("resource_add_finish(failed writer)", status);
    }

    FfResourceAdd *writer = NULL;
    status = ff_resource_add_begin(fresh, (const uint8_t *)"image/png", 9,
                                   sizeof image_bytes, &writer);
    if (status != 0 || writer == NULL) {
        return fail("resource_add_begin", status);
    }
    status = ff_resource_add_write(writer, image_bytes, 2);
    if (status != 0) {
        ff_resource_add_abort(writer);
        return fail("resource_add_write(first)", status);
    }
    status = ff_resource_add_finish(writer, NULL);
    if (status != FF_INVALID_ARGUMENT) {
        ff_resource_add_abort(writer);
        return fail("resource_add_finish(null id)", status);
    }
    status = ff_resource_add_write(writer, image_bytes + 2, 2);
    if (status != 0) {
        ff_resource_add_abort(writer);
        return fail("resource_add_write(second)", status);
    }
    uint8_t resource_id[32];
    memset(resource_id, 0, sizeof resource_id);
    status = ff_resource_add_finish(writer, resource_id);
    if (status != 0) {
        return fail("resource_add_finish", status);
    }
    FfResourceMeta added_meta;
    memset(&added_meta, 0, sizeof added_meta);
    status = ff_resource_meta(fresh, resource_id, &added_meta);
    if (status != 0 || added_meta.size != sizeof image_bytes ||
        added_meta.media_type_len != 9 ||
        memcmp(added_meta.media_type, "image/png", 9) != 0) {
        return fail("resource_meta(added)", status);
    }
    uint8_t read_back[4];
    size_t read_back_written = 0;
    status = ff_resource_read(fresh, resource_id, 0, read_back, sizeof read_back,
                              &read_back_written);
    if (status != 0 || read_back_written != sizeof image_bytes ||
        memcmp(read_back, image_bytes, sizeof image_bytes) != 0) {
        return fail("resource_read(added)", status);
    }
    FfResourceAdd *duplicate = NULL;
    status = ff_resource_add_begin(fresh, (const uint8_t *)"image/png", 9,
                                   sizeof image_bytes, &duplicate);
    if (status != 0 || duplicate == NULL) {
        return fail("resource_add_begin(duplicate)", status);
    }
    status = ff_resource_add_write(duplicate, image_bytes, sizeof image_bytes);
    if (status != 0) {
        ff_resource_add_abort(duplicate);
        return fail("resource_add_write(duplicate)", status);
    }
    uint8_t duplicate_id[32];
    memset(duplicate_id, 0, sizeof duplicate_id);
    status = ff_resource_add_finish(duplicate, duplicate_id);
    if (status != 0 || memcmp(duplicate_id, resource_id, sizeof resource_id) != 0) {
        return fail("resource_add_finish(duplicate)", status);
    }

    /*
     * Insert Image: constructs one Add edit, rejects a missing resource, and
     * commits once; the object count grows by one.
     */
    uint32_t natural_wh[2] = {1u, 1u};
    float frame_xywh[4] = {0.0f, 0.0f, 10.0f, 10.0f};
    FfObjId image_id = {0u, 0u};
    FfEdit *insert_edit = NULL;
    status = ff_edit_insert_image(fresh, resource_id, natural_wh, frame_xywh, 0u,
                                  &image_id, &insert_edit);
    if (status != 0 || insert_edit == NULL || image_id.counter == 0u) {
        if (insert_edit != NULL) {
            ff_edit_cancel(insert_edit);
        }
        return fail("edit_insert_image", status);
    }
    status = ff_edit_commit(insert_edit);
    if (status != 0 || ff_doc_object_count(fresh) != 2) {
        return fail("edit_insert_image(commit)", status);
    }
    const uint8_t missing_resource_id[32] = {0};
    FfEdit *missing_insert = NULL;
    status = ff_edit_insert_image(fresh, missing_resource_id, natural_wh, frame_xywh, 0u,
                                  NULL, &missing_insert);
    if (status != FF_NOT_FOUND || missing_insert != NULL) {
        return fail("edit_insert_image(missing resource)", status);
    }
    const uint32_t bad_natural[2] = {0u, 1u};
    status = ff_edit_insert_image(fresh, resource_id, bad_natural, frame_xywh, 0u,
                                  NULL, &missing_insert);
    if (status != FF_INVALID_ARGUMENT || missing_insert != NULL) {
        return fail("edit_insert_image(bad natural)", status);
    }

    /*
     * Insert Embedded: no poster is allowed, flags/reserved are validated,
     * a missing poster is NotFound, and commit grows the object count.
     */
    FfEmbeddedInsert embedded;
    memset(&embedded, 0, sizeof embedded);
    embedded.struct_version = 1u;
    memcpy(embedded.media_type, "image/png", 9);
    embedded.media_type_len = 9;
    memcpy(embedded.resource_id, resource_id, sizeof resource_id);
    embedded.has_resource = 1u;
    embedded.natural_wh[0] = 1u;
    embedded.natural_wh[1] = 1u;
    embedded.frame_xywh[0] = 20.0f;
    embedded.frame_xywh[1] = 20.0f;
    embedded.frame_xywh[2] = 10.0f;
    embedded.frame_xywh[3] = 10.0f;
    FfObjId embedded_id = {0u, 0u};
    FfEdit *embedded_edit = NULL;
    status = ff_edit_insert_embedded(fresh, &embedded, &embedded_id, &embedded_edit);
    if (status != 0 || embedded_edit == NULL || embedded_id.counter == 0u) {
        if (embedded_edit != NULL) {
            ff_edit_cancel(embedded_edit);
        }
        return fail("edit_insert_embedded", status);
    }
    status = ff_edit_commit(embedded_edit);
    if (status != 0 || ff_doc_object_count(fresh) != 3) {
        return fail("edit_insert_embedded(commit)", status);
    }
    FfEmbeddedInsert bad_embedded = embedded;
    bad_embedded.has_resource = 0u;
    FfEdit *bad_embedded_edit = NULL;
    status = ff_edit_insert_embedded(fresh, &bad_embedded, NULL, &bad_embedded_edit);
    if (status != FF_INVALID_ARGUMENT || bad_embedded_edit != NULL) {
        return fail("edit_insert_embedded(has_resource)", status);
    }
    FfEmbeddedInsert missing_poster = embedded;
    missing_poster.has_poster = 1u;
    status = ff_edit_insert_embedded(fresh, &missing_poster, NULL, &bad_embedded_edit);
    if (status != FF_NOT_FOUND || bad_embedded_edit != NULL) {
        return fail("edit_insert_embedded(missing poster)", status);
    }
    FfEmbeddedInsert bad_reserved = embedded;
    bad_reserved.reserved = 1u;
    status = ff_edit_insert_embedded(fresh, &bad_reserved, NULL, &bad_embedded_edit);
    if (status != FF_INVALID_ARGUMENT || bad_embedded_edit != NULL) {
        return fail("edit_insert_embedded(reserved)", status);
    }

    /*
     * Read-only boot report: the directory holding the fixture is an empty
     * store root, so the report is a normal first run. The size query writes
     * nothing and the retry emits the pinned schema identifier.
     */
    if (ff_boot_report_schema() != 1) {
        fprintf(stderr, "unexpected boot report schema %u\n", ff_boot_report_schema());
        return 1;
    }
    char store_root[4096];
    snprintf(store_root, sizeof store_root, "%s", argv[1]);
    char *slash = strrchr(store_root, '/');
    if (slash == NULL) {
        snprintf(store_root, sizeof store_root, ".");
    } else if (slash == store_root) {
        slash[1] = '\0';
    } else {
        *slash = '\0';
    }
    FfStore *store = NULL;
    status = ff_store_open(NULL, &store);
    if (status != FF_INVALID_ARGUMENT || store != NULL) {
        return fail("store_open(null)", status);
    }
    status = ff_store_open(store_root, &store);
    if (status != 0 || store == NULL) {
        return fail("store_open", status);
    }
    size_t report_needed = 0;
    status = ff_boot_report(store, NULL, 0, &report_needed);
    if (status != FF_BUFFER_FULL || report_needed == 0 || report_needed > 65536u) {
        return fail("boot_report(size query)", status);
    }
    uint8_t *report = malloc(report_needed + 1);
    if (report == NULL) {
        ff_store_close(store);
        return 1;
    }
    size_t report_written = 0;
    status = ff_boot_report(store, report, report_needed, &report_written);
    if (status != 0 || report_written != report_needed) {
        free(report);
        ff_store_close(store);
        return fail("boot_report", status);
    }
    report[report_written] = '\0';
    if (strstr((const char *)report, "\"schema\":\"fastform.boot-report/1\"") == NULL ||
        strstr((const char *)report, "\"outcome\":\"normal\"") == NULL ||
        strstr((const char *)report, "\"truncated\":false") == NULL) {
        free(report);
        ff_store_close(store);
        fprintf(stderr, "boot_report JSON shape mismatch\n");
        return 1;
    }
    free(report);
    ff_store_close(store);
    ff_store_close(NULL);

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
