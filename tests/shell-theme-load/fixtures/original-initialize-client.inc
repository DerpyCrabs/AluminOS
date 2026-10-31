u32 initialize_client(u64 id,u32 width,u32 height,AluminOSShell::ShellView::InstallBindings install,
    AluminOSShell::ViewProfile const* profile,AluminOSShell::ShellView*& output)
{
    output=nullptr;
    if (id<=last_view || !dimensions(width,height)) return 1;
    auto theme=Gfx::load_system_theme("/res/themes/Default.ini");
    if (theme.is_error()) return 5;
    auto palette=Gfx::Palette(Gfx::PaletteImpl::create_with_anonymous_buffer(theme.release_value()));
    auto& vm=Web::Bindings::main_thread_vm();
    last_view=id;
    auto view=GC::make_root(vm.heap().allocate<AluminOSShell::ShellView>(id,move(palette),
        Web::DevicePixelRect{0,0,static_cast<int>(width),static_cast<int>(height)},install,profile));
    auto result=view->initialize_page(vm);
    if (result.is_exception()) {view->close();retired_views.append(view);collection_requested=true;return 6;}
    views.append(view);
    output=view.ptr();
    return 0;
}
