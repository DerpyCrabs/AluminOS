// Execute extracted production binding functions with a deterministic JS API
// facade. Real frontend SDK compilation separately checks the engine API/ABI.

#include <tuple>
#include <cassert>
#include <cstdint>
#include <functional>
#include <iomanip>
#include <iostream>
#include <map>
#include <optional>
#include <sstream>
#include <string>
#include <string_view>
#include <utility>
#include <variant>
#include <vector>
using u64=uint64_t;using i64=int64_t;using std::move;using namespace std::literals;
using StringView=std::string_view;
struct String {std::string value;String()=default;String(std::string v):value(move(v)){}String(StringView v):value(v){}auto const& bytes()const{return value;}String to_utf8()const{return *this;}bool is_empty()const{return value.empty();}operator StringView()const{return value;}};
template<class T>struct Optional:std::optional<T>{using std::optional<T>::optional;T release_value(){return move(this->value());}bool operator!=(T const& other)const{return !this->has_value()||this->value()!=other;}};
namespace GC {template<class T>using Ref=T*;template<class T>T* make_root(T* p){return p;}}
namespace JS {
struct Object;struct VM;struct NativeFunction;struct Realm{};struct Error {std::string message;};struct TypeError{};
struct Value {
    std::variant<std::monostate,bool,String,Object*> data;
    Value()=default;Value(bool v):data(v){}Value(String v):data(move(v)){}Value(Object* v):data(v){}
    bool is_object()const{return std::holds_alternative<Object*>(data);}bool is_boolean()const{return std::holds_alternative<bool>(data);}bool is_string()const{return std::holds_alternative<String>(data);}bool is_undefined()const{return std::holds_alternative<std::monostate>(data);}
    bool as_bool()const{return std::get<bool>(data);}bool to_boolean()const{return is_boolean()?as_bool():!is_undefined();}Object& as_object()const{return *std::get<Object*>(data);}
    struct StringResult;
    auto to_utf16_string(VM&)const;
};
template<class T>struct ThrowCompletionOr {
    std::variant<T,Error> data;
    ThrowCompletionOr(T value):data(move(value)){}ThrowCompletionOr(Error error):data(move(error)){}
    bool is_error()const{return std::holds_alternative<Error>(data);}Error release_error(){return std::get<Error>(data);}T release_value(){return move(std::get<T>(data));}
};
auto Value::to_utf16_string(VM&)const {return is_string()?ThrowCompletionOr<String>(std::get<String>(data)):ThrowCompletionOr<String>(Error{"not a string"});}
inline Value js_undefined(){return {};}
constexpr int default_attributes=0;
std::vector<Object*> allocated;
struct Object {
    std::map<std::string,Value> fields;std::function<void(std::string const&)> on_get;
    virtual ~Object()=default;
    static Object* create(Realm&,std::nullptr_t){auto* p=new Object;allocated.push_back(p);return p;}
    void define_direct_property(std::string key,Value value,int){fields[move(key)]=move(value);}
    ThrowCompletionOr<Value> get(std::string const& name){if(on_get)on_get(name);return fields.contains(name)?fields.at(name):Value{};}
};
struct VM {
    Object* global=nullptr;Realm realm;std::vector<Value> arguments;
    struct {std::string then="then";} names;
    Object& global_object(){return *global;}Realm* current_realm(){return &realm;}Value argument(size_t i){return i<arguments.size()?arguments[i]:Value{};}
    template<class T>ThrowCompletionOr<Value> throw_completion(std::u16string_view message) {
        return Error{std::string(message.begin(), message.end())};
    }
};
struct PrimitiveString {static Value create(VM&,StringView value){return String(value);}static Value create(VM&,String const& value){return value;}};
struct NativeFunction:Object {
    std::function<ThrowCompletionOr<Value>(VM&)> callback;
    template<class F>static NativeFunction* create(Realm&,F fn,int){auto* p=new NativeFunction;p->callback=fn;allocated.push_back(p);return p;}
};
template<class... Args>ThrowCompletionOr<Value> call(VM& vm,Value fn,Value,Args... args){
    if(!fn.is_object())return Error{"not callable"};auto* function=dynamic_cast<NativeFunction*>(&fn.as_object());if(!function)return Error{"not callable"};
    auto previous=move(vm.arguments);vm.arguments={Value(args)...};auto result=function->callback(vm);vm.arguments=move(previous);return result;
}
struct Promise:Object {
    enum class State {Pending,Resolved,Rejected};State state=State::Pending;Value result;
    NativeFunction* callback=nullptr;Promise* chain=nullptr;
    void settle(VM& vm,Value value,bool success=true){state=success?State::Resolved:State::Rejected;result=value;if(forward)forward->settle(vm,value,success);if(!chain)return;if(!success){chain->settle(vm,value,false);return;}auto r=call(vm,Value(callback),Value{},value);if(r.is_error()){chain->settle(vm,Value{},false);return;}auto output=r.release_value();if(output.is_object())if(auto* promise=dynamic_cast<Promise*>(&output.as_object())){promise->follow(vm,chain);return;}chain->settle(vm,output);}
    void follow(VM& vm,Promise* target){if(state!=State::Pending)target->settle(vm,result,state==State::Resolved);else forward=target;}
    Promise* forward=nullptr;
    void resolve(VM& vm,Value value,bool success=true){settle(vm,value,success);}
    static Promise* create(VM& vm){auto* promise=new Promise;allocated.push_back(promise);promise->fields["then"]=NativeFunction::create(vm.realm,[promise](VM& vm)->ThrowCompletionOr<Value>{
        auto callback=vm.argument(0);if(!callback.is_object())return Error{"bad continuation"};promise->callback=dynamic_cast<NativeFunction*>(&callback.as_object());promise->chain=create(vm);if(promise->state!=State::Pending)promise->settle(vm,promise->result,promise->state==State::Resolved);return Value(promise->chain);
    },1);return promise;}
};
struct JSONObject {static ThrowCompletionOr<Optional<String>> stringify_impl(VM&,Value value,Value,Value){auto& fields=value.as_object().fields;assert(fields.at("absolute").is_boolean()&&!fields.at("absolute").as_bool());std::ostringstream out;out<<"{\"path\":"<<std::quoted(std::get<String>(fields.at("path").data).value)<<",\"absolute\":false}";return Optional<String>{String(out.str())};}};
}
#define TRY(expr) ({auto r=(expr);if(r.is_error())return r.release_error();r.release_value();})
template<class T>bool is(JS::Object& object){return dynamic_cast<T*>(&object);}
template<class T>T& as(JS::Object& object){return static_cast<T&>(object);}
namespace GC {
struct Heap {
    static Heap& the() { static Heap heap; return heap; }
};
template<class... Values>
auto captures(Values... values) { return std::make_tuple(values...); }
template<class Captures, class Callback>
auto create_function(Heap&, Captures values, Callback callback) {
    return [values, callback](JS::VM& vm) {
        return std::apply([&](auto... arguments) { return callback(arguments..., vm); }, values);
    };
}
template<class T> struct Ptr {
    T* value;
    T* ptr() const { return value; }
    T* operator->() const { return value; }
    explicit operator bool() const { return value; }
};
}
namespace Web::HTML { using CrossProcessId = u64; }
namespace Web::DOM {
struct Document {
    bool active=true;
    u64 identity=40;
    bool is_fully_active() const { return active; }
    Web::HTML::CrossProcessId id() const { return identity; }
};
}
namespace Web::HTML {
struct Window : JS::Object {
    DOM::Document document;
    DOM::Document& associated_document() { return document; }
};
}
namespace Web::HTML {
Web::HTML::Window* window_from_global_object(JS::Object& global) { return dynamic_cast<Web::HTML::Window*>(&global); }
}
namespace AluminOSShell {
Web::DOM::Document* bound=nullptr;
GC::Ptr<Web::DOM::Document> active_document(u64 view) { return {view==3 ? bound : nullptr}; }
}
JS::Value js_string(JS::VM&, StringView text) { return String(text); }
std::string key(StringView text){return std::string(text);}
struct Target {String path;bool directory;String media_type;bool reader;};
struct Result {bool failure=false;bool is_error()const{return failure;}};
struct Host {
    bool active=true,reject=false;unsigned roots=0;std::vector<Target> launched;
    Result open(u64,StringView path,bool){assert(path.empty());roots++;return {reject};}
    Result open_resolved(u64,Target const& target){if(!reject)launched.push_back(target);return {reject};}
} backend;
Host* host=&backend;
bool live(u64 view){return view==3&&host->active;}
JS::Value promise(JS::VM& vm,bool success){auto* p=JS::Promise::create(vm);p->resolve(vm,{},success);return p;}
#include "native-open.inc"
struct Test {
    Web::HTML::Window window;JS::VM vm;JS::Promise* response=nullptr;JS::Promise* json=nullptr;
    unsigned requests=0,json_calls=0;JS::Value options,completion;std::string route;
    Test(){backend=Host{};vm.global=&window;AluminOSShell::bound=&window.document;window.fields["fetch"]=JS::NativeFunction::create(vm.realm,[this](JS::VM& vm)->JS::ThrowCompletionOr<JS::Value>{requests++;route=std::get<String>(vm.argument(0).data).value;options=vm.argument(1);response=JS::Promise::create(vm);return JS::Value(response);},2);}
    JS::Value start(std::string path,bool reader=false){vm.arguments={String(move(path)),reader};auto r=open(3,vm);assert(!r.is_error());completion=r.release_value();return completion;}
    bool resolved(){return dynamic_cast<JS::Promise*>(&completion.as_object())->state==JS::Promise::State::Resolved;}
    bool rejected(){return dynamic_cast<JS::Promise*>(&completion.as_object())->state==JS::Promise::State::Rejected;}
    JS::Object* target(std::string path="logical/without-extension",bool directory=false,std::string type="image"){
        auto* value=JS::Object::create(vm.realm,nullptr);value->fields={{"path",String(move(path))},{"isDirectory",directory},{"mediaType",String(move(type))}};return value;
    }
    void respond(bool ok=true){auto* value=JS::Object::create(vm.realm,nullptr);value->fields["ok"]=ok;value->fields["json"]=JS::NativeFunction::create(vm.realm,[this](JS::VM& vm)->JS::ThrowCompletionOr<JS::Value>{json_calls++;json=JS::Promise::create(vm);return JS::Value(json);},0);response->resolve(vm,value);}
    void finish(JS::Value target){assert(json);json->resolve(vm,target);}
};
int main(){
    {Test t;t.start("incoming.png",true);assert(t.requests==1&&backend.launched.empty()&&backend.roots==0);assert(t.route=="https://aluminos.test/api/desktop/resolve");auto& options=t.options.as_object().fields;assert(std::get<String>(options.at("method").data).value=="POST"&&std::get<String>(options.at("credentials").data).value=="same-origin");assert(std::get<String>(options.at("body").data).value=="{\"path\":\"incoming.png\",\"absolute\":false}");t.respond();t.finish(t.target());assert(backend.launched.size()==1&&backend.launched[0].path.value=="logical/without-extension"&&backend.launched[0].media_type.value=="image"&&!backend.launched[0].directory&&backend.launched[0].reader&&t.resolved());}
    {Test t;t.start("folder.with.dot");t.respond();t.finish(t.target("folder.with.dot",true,"folder"));assert(backend.launched.size()==1&&backend.launched[0].directory&&t.resolved());}
    {Test t;t.start("");assert(backend.roots==1&&t.requests==0&&t.resolved());}
    {Test t;t.vm.arguments={t.target("already-resolved",false,"text")};auto result=open_resolved(3,t.vm);assert(!result.is_error()&&t.requests==0&&backend.launched.size()==1);}
    {Test t;t.start(std::string(65536,'x'));assert(t.requests==1);t.respond();t.finish(t.target(std::string(65536,'x')));assert(backend.launched.size()==1&&backend.launched[0].path.value.size()==65536&&t.resolved());}
    {Test t;t.start("a");t.respond(false);assert(t.json_calls==0&&backend.launched.empty()&&t.rejected());}
    {Test t;t.start("a");backend.active=false;t.respond();assert(t.json_calls==0&&backend.launched.empty()&&t.rejected());}
    {Test t;t.start("a");t.window.document.identity++;t.respond();assert(t.json_calls==0&&backend.launched.empty()&&t.rejected());}
    {Test t;t.start("a");t.respond();t.window.document.active=false;t.finish(t.target());assert(backend.launched.empty()&&t.rejected());}
    {Test t;t.start("a");t.respond();auto* value=t.target();value->fields["isDirectory"]=String("yes"sv);t.finish(value);assert(backend.launched.empty()&&t.rejected());}


    {Test t;t.start("a");t.respond();auto* value=t.target();value->on_get=[&t](auto const&){t.window.document.active=false;};t.finish(value);assert(backend.launched.empty()&&t.rejected());}
    {Test t;t.start("a");t.response->resolve(t.vm,{},false);assert(backend.launched.empty()&&t.json_calls==0&&t.rejected());}
    {Test t;t.start("a");t.respond();backend.reject=true;t.finish(t.target());assert(backend.launched.empty()&&t.rejected());}
    std::cout<<"PASS actual native path resolver: HTTP schema, associations, stale source, rejection and root compatibility\n";
    for(auto* object:JS::allocated)delete object;
}
