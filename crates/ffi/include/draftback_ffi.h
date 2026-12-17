#ifndef DRAFTBACK_FFI_H
#define DRAFTBACK_FFI_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

typedef struct DraftbackEngine DraftbackEngine;

DraftbackEngine *draftback_engine_new(void);
void draftback_engine_free(DraftbackEngine *engine);
void draftback_free_string(char *ptr);

uint64_t draftback_poll_revision(const DraftbackEngine *engine);
char *draftback_get_status_json(const DraftbackEngine *engine);
char *draftback_search_drafts_json(
    const DraftbackEngine *engine,
    const char *query,
    const char *mode,
    size_t limit
);
char *draftback_get_storage_stats_json(const DraftbackEngine *engine);
char *draftback_update_settings_json(const DraftbackEngine *engine, const char *settings_json);
bool draftback_toggle_pause(const DraftbackEngine *engine);
char *draftback_prune_now_json(const DraftbackEngine *engine);
size_t draftback_clear_all(const DraftbackEngine *engine);
bool draftback_request_accessibility(void);
void draftback_set_input_source(const DraftbackEngine *engine, const char *input_source_id);
void draftback_trim_memory(const DraftbackEngine *engine);

#endif
