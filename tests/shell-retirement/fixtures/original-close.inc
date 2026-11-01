void ShellView::close()
{
    aluminos_browser_v1_assert_owner_thread();
    if (!m_open) return;
    m_inputs.clear();
    VERIFY(m_interaction->run(InteractionState::Blur)==0);
    m_open = false;
    if (m_paint_refresh_timer) m_paint_refresh_timer->stop();
    m_paint_refresh_timer = nullptr;
    if (m_page && m_page->top_level_traversable_is_initialized()) {
        // This pinned Document::abort leaves cancellation of document Fetches
        // unimplemented. A UI-only view owns these producers: stop their public
        // controllers before destroying the document and dropping the Page.
        // Copy controllers first; stop_fetch may remove queued document tasks.
        Vector<GC::Root<Web::Fetch::Infrastructure::FetchController>> controllers;
        for (auto const& navigable:Web::HTML::all_navigables()) {
            auto document=navigable->active_document();
            if (!document || &document->page()!=m_page.ptr()) continue;
            for (auto& record:Web::HTML::relevant_settings_object(*document).fetch_group()) {
                if (auto controller=record.fetch_controller()) controllers.append(GC::make_root(controller));
            }
        }
        // Complete only this PageClient's owned native requests through the
        // existing bridge. ResourceLoader's completion removes its active entry;
        // stop_fetch alone clears callbacks before that normal cleanup can run.
        auto requests=m_network_requests.values();
        dbgln("Shell retirement cancel view={} requests={} controllers={}",m_id,requests.size(),controllers.size());
        for (auto id:requests) {
            aluminos_browser_v1_request_cancel(id);
            aluminos_browser_v1_response_finish(id,ALUMINOS_BROWSER_NETWORK_CANCELLED);
        }

        for (auto const& controller:controllers) controller->stop_fetch();
        m_retiring_navigable=GC::Weak<Web::HTML::Navigable>(*m_page->top_level_traversable());
        m_page->top_level_traversable()->destroy_top_level_traversable();
    }
    // Keep this client rooted until the navigable is collected and its renderer
    // has joined, then drain callbacks through an owner queue barrier.
    m_page=nullptr;
    m_inputs.clear();
    m_front = nullptr;
    m_back = nullptr;
    on_error = nullptr; on_input_finished = nullptr; on_title = nullptr; on_url = nullptr;
}
