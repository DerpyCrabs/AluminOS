// A timer carries tagged/scalar state. Conservatively scanning a C++ closure
// also scans inactive Variant/Optional storage and padding, which can retain
// unrelated layout trees. Trace only the actual GC references instead.
class TimerTaskState final : public GC::Cell {
    GC_CELL(TimerTaskState, GC::Cell);
    GC_DECLARE_ALLOCATOR(TimerTaskState);
public:
    TimerTaskState(TimerHandler callback, i32 delay, GC::RootVector<JS::Value>& values,
        bool repeating, i32 timer_id, Script const* script, Optional<i32> previous)
        : handler(move(callback)), timeout(delay)
        , arguments(move(static_cast<Vector<JS::Value>&>(values)))
        , repeat(repeating), id(timer_id), initiating_script(script), previous_id(previous)
    {
    }
    TimerHandler handler;
    i32 timeout;
    Vector<JS::Value> arguments;
    bool repeat;
    i32 id;
    GC::Ptr<Script const> initiating_script;
    Optional<i32> previous_id;
private:
    void visit_edges(Visitor& visitor) override
    {
        Base::visit_edges(visitor);
        handler.visit([&](GC::Ref<WebIDL::CallbackType> callback) { visitor.visit(callback); },
            [](String const&) {});
        visitor.visit(arguments);
        visitor.visit(initiating_script);
    }
};
GC_DEFINE_ALLOCATOR(TimerTaskState);
