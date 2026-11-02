#pragma once
#include <LibGC/Cell.h>
namespace GC {
// Graph inspection traverses values normally. Marking follows a weak value
// only after its key is reachable independently of this weak association.
void visit_ephemeron(Cell::Visitor&, Cell& key, Cell& value);
}
