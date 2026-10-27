#include <aluminos/interaction-v1.h>
#define L(T,S,A) _Static_assert(sizeof(T)==S && _Alignof(T)==A, #T)
#define O(T,F,V) _Static_assert(offsetof(T,F)==V, #T "." #F)
L(AluminosInteractionSession,16,8); O(AluminosInteractionSession,client,0); O(AluminosInteractionSession,generation,8);
L(AluminosInteractionOwnedText,32,8); O(AluminosInteractionOwnedText,data,0); O(AluminosInteractionOwnedText,size,8); O(AluminosInteractionOwnedText,owner,16); O(AluminosInteractionOwnedText,release,24);
L(AluminosInteractionEdit,40,8); O(AluminosInteractionEdit,session,0); O(AluminosInteractionEdit,action,16); O(AluminosInteractionEdit,clipboard_command,20); O(AluminosInteractionEdit,text,24); O(AluminosInteractionEdit,text_size,32);
L(AluminosInteractionEdits,32,8); O(AluminosInteractionEdits,edits,0); O(AluminosInteractionEdits,count,8); O(AluminosInteractionEdits,owner,16); O(AluminosInteractionEdits,release,24);
L(AluminosInteractionResult,40,8); O(AluminosInteractionResult,status,0); O(AluminosInteractionResult,edits,8);
L(AluminosInteractionFocusResult,56,8); O(AluminosInteractionFocusResult,status,0); O(AluminosInteractionFocusResult,has_session,4); O(AluminosInteractionFocusResult,session,8); O(AluminosInteractionFocusResult,cancelled,24);
L(AluminosInteractionKeyEvent,16,4); O(AluminosInteractionKeyEvent,key,0); O(AluminosInteractionKeyEvent,us_label,4); O(AluminosInteractionKeyEvent,pressed,8); O(AluminosInteractionKeyEvent,modifiers,12);
#define F(name,type) _Static_assert(__builtin_types_compatible_p(__typeof__(&aluminos_browser_v1_interaction_##name), type), #name)
F(focus, AluminosInteractionFocusResult (*)(uint32_t,uint64_t));
F(is_current, uint32_t (*)(AluminosInteractionSession));
F(key, AluminosInteractionResult (*)(AluminosInteractionSession,AluminosInteractionKeyEvent));
F(commit, AluminosInteractionResult (*)(AluminosInteractionSession));
F(cancel, AluminosInteractionResult (*)(AluminosInteractionSession));
F(command, AluminosInteractionResult (*)(AluminosInteractionSession,uint32_t,AluminosInteractionOwnedText));
