#include <aluminos/interaction-v1.h>
#include <stddef.h>
static_assert(sizeof(AluminosInteractionKeyEvent) == 16);
static_assert(sizeof(AluminosInteractionSession) == 16);
static_assert(sizeof(AluminosInteractionOwnedText) == 32);
static_assert(sizeof(AluminosInteractionFrontendState) == 104);
static_assert(offsetof(AluminosInteractionFrontendState, session) == 32);
static_assert(offsetof(AluminosInteractionFrontendState, caret_x) == 48);
static_assert(offsetof(AluminosInteractionFrontendState, preedit) == 72);
static_assert(ALUMINOS_INTERACTION_PASSTHROUGH == 10);
