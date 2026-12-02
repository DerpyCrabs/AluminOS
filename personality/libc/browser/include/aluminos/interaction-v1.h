#ifndef ALUMINOS_BROWSER_INTERACTION_V1_H
#define ALUMINOS_BROWSER_INTERACTION_V1_H
#include <stddef.h>
#include <stdint.h>
#ifdef __cplusplus
extern "C" {
#endif
/* Personality bridge to the ONE system Interaction owner. This is a C ABI,
 * not the Rust layout and not a kernel interface or serialized protocol.
 * All calls, result application and releases occur on the engine owner thread.
 * Calls are synchronous and MUST NOT dispatch callbacks or pump the event loop.
 * Apply the complete result before changing focus/selection or processing input.
 */
typedef struct { uint64_t client, generation; } AluminosInteractionSession;
/* UTF-8 allocation transferred by value. Receiver calls release(owner) exactly
 * once, including rejection/error. Empty text is valid; release may be null only
 * for an empty value with no allocation. Never free through the other allocator.
 * No embedded Rust String/Vec, C string termination or borrowed selection. */
typedef struct {
    const uint8_t *data;
    size_t size;
    void *owner;
    void (*release)(void *owner);
} AluminosInteractionOwnedText;
enum AluminosInteractionStatus {
    ALUMINOS_INTERACTION_OK = 0,
    ALUMINOS_INTERACTION_STALE_SESSION = 1,
    ALUMINOS_INTERACTION_SESSION_EXHAUSTED = 2,
    ALUMINOS_INTERACTION_INVALID_US_KEY = 3,
    ALUMINOS_INTERACTION_CLIPBOARD_UNSET = 4
};
enum AluminosInteractionAction {
    ALUMINOS_INTERACTION_PREEDIT = 1,
    ALUMINOS_INTERACTION_COMMIT = 2,
    ALUMINOS_INTERACTION_CANCEL = 3,
    ALUMINOS_INTERACTION_INSERT_TEXT = 4,
    ALUMINOS_INTERACTION_BACKSPACE = 5,
    ALUMINOS_INTERACTION_DELETE_SELECTION = 6,
    ALUMINOS_INTERACTION_CLIPBOARD_REQUEST = 7
};
enum AluminosInteractionClipboardCommand {
    ALUMINOS_INTERACTION_COPY = 1,
    ALUMINOS_INTERACTION_CUT = 2,
    ALUMINOS_INTERACTION_PASTE = 3
};
/* Text below is borrowed from the owned batch until its release, not an
 * independently released allocation. Text actions may have empty UTF-8 text.
 * clipboard_command is meaningful only for CLIPBOARD_REQUEST. */
typedef struct {
    AluminosInteractionSession session;
    uint32_t action, clipboard_command;
    const uint8_t *text;
    size_t text_size;
} AluminosInteractionEdit;
typedef struct {
    const AluminosInteractionEdit *edits;
    size_t count;
    void *owner;
    void (*release)(void *owner);
} AluminosInteractionEdits;
/* Successful empty result means no edit, not successful document mutation.
 * Error results contain an empty, non-owning edits value. */
typedef struct { uint32_t status; AluminosInteractionEdits edits; } AluminosInteractionResult;
typedef struct {
    uint32_t status;
    uint32_t has_session;
    AluminosInteractionSession session;
    /* At most one Cancel addressed to the OLD session. Apply to that editor's
     * transient display even though it is stale; discard if editor destroyed. */
    AluminosInteractionEdits cancelled;
} AluminosInteractionFocusResult;
enum AluminosInteractionKey {
    ALUMINOS_INTERACTION_KEY_US = 1,
    ALUMINOS_INTERACTION_KEY_DEAD_ACUTE = 2,
    ALUMINOS_INTERACTION_KEY_BACKSPACE = 3,
    ALUMINOS_INTERACTION_KEY_ESCAPE = 4,
    ALUMINOS_INTERACTION_KEY_ENTER = 5,
    ALUMINOS_INTERACTION_KEY_TAB = 6,
    ALUMINOS_INTERACTION_KEY_OTHER = 7
};
enum AluminosInteractionModifier {
    ALUMINOS_INTERACTION_SHIFT = 1,
    ALUMINOS_INTERACTION_CAPS_LOCK = 2,
    ALUMINOS_INTERACTION_CONTROL = 4,
    ALUMINOS_INTERACTION_ALT = 8,
    ALUMINOS_INTERACTION_META = 16
};
typedef struct {
    uint32_t key;
    uint32_t us_label; /* unshifted lowercase/ASCII US label, not a scan code */
    uint32_t pressed; /* 0 Released, 1 Pressed; repeats are Pressed */
    uint32_t modifiers;
} AluminosInteractionKeyEvent;
/* has_client=0 blurs; otherwise each call mints a new session, even same client.
 * Tokens are opaque identities of the persistent system service. Never mint,
 * reuse or mix tokens between service instances in the C++ frontend. */
AluminosInteractionFocusResult aluminos_browser_v1_interaction_focus(uint32_t has_client, uint64_t client);
uint32_t aluminos_browser_v1_interaction_is_current(AluminosInteractionSession);
AluminosInteractionResult aluminos_browser_v1_interaction_key(AluminosInteractionSession, AluminosInteractionKeyEvent);
AluminosInteractionResult aluminos_browser_v1_interaction_commit(AluminosInteractionSession);
AluminosInteractionResult aluminos_browser_v1_interaction_cancel(AluminosInteractionSession);
/* Always consumes selection. Copy/Cut receive actual owned selection text;
 * Paste receives an empty non-owning value. Copy leaves composition intact.
 * Cut's DeleteSelection must delete exactly the supplied selection before any
 * more input. On edit failure report failure; clipboard already contains copy.
 * Read-only editors must not issue Cut/Paste. Unset Paste leaves preedit intact.
 */
AluminosInteractionResult aluminos_browser_v1_interaction_command(AluminosInteractionSession, uint32_t command, AluminosInteractionOwnedText selection);
/* Platform clipboard callbacks run on the native owner after WebContent's
 * activation checks. Write copies UTF-8 synchronously. Read calls receive once for a set
 * value (including empty) and zero times for an unset clipboard. */
void aluminos_browser_v1_clipboard_write(size_t, void *context, void (*copy)(void *, uint8_t *, size_t));
uint64_t aluminos_browser_v1_clipboard_generation(void);
uint64_t aluminos_browser_v1_clipboard_write_secret(uint64_t generation, size_t, void *context, void (*copy)(void *, uint8_t *, size_t));
void aluminos_browser_v1_clipboard_clear_secret(uint64_t generation);
void aluminos_browser_v1_clipboard_read(void *context, void (*receive)(void *, const uint8_t *, size_t));
/* Additive frontend results. 1..4 remain the system statuses above. */
enum AluminosInteractionFrontendStatus {
    ALUMINOS_INTERACTION_PASSTHROUGH = 10,
    ALUMINOS_INTERACTION_NO_EDITOR = 11,
    ALUMINOS_INTERACTION_BUSY = 12,
    ALUMINOS_INTERACTION_EDIT_REJECTED = 13,
    ALUMINOS_INTERACTION_UNSUPPORTED_EDITOR = 14,
    ALUMINOS_INTERACTION_INVALID_RESULT = 15
};
/* Caller owns preedit and releases it even if caret_valid=0. Geometry is device
 * pixels relative to this view; no fabricated fallback rectangle. Parent draws
 * a transient native overlay, never inserts this text into the document.
 * Query after input/pump, before presenting overlay. No renderer callback. */
typedef struct {
    uint32_t focused, editable, caret_valid, composing;
    uint64_t view_id, editor_id;
    AluminosInteractionSession session;
    int32_t caret_x, caret_y, caret_width, caret_height;
    uint32_t selection_start, selection_end; /* UTF-16 code units */
    AluminosInteractionOwnedText preedit;
} AluminosInteractionFrontendState;
/* Preedit is transient display, Commit replaces composition anchor/selection;
 * Cancel clears only preedit. InsertText uses current selection/caret. Editor
 * owns grapheme deletion, undo and editability. Cancel before caret movement.
 * Parent implements these imports; declarations do not provide input runtime.
 */
#ifdef __cplusplus
}
#endif
#endif
