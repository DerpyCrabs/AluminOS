use aluminos_desktop::{Desktop,outputs::Layout};
use aluminos_scene::{Rect,Point};
use aluminos_input::{Axis,Event,InputSink};
fn monitors()->[Rect;2] {[Rect{x:0,y:0,width:1920,height:1280},Rect{x:1920,y:0,width:2560,height:1600}]}
#[test]
fn layout_holes_boundaries_and_overflow() {
    let outputs=monitors();let layout=Layout::new(&outputs).unwrap();
    assert_eq!(layout.extent(),(4480,1600));
    assert_eq!(layout.nearest(Point{x:1919,y:100}),(0,Point{x:1919,y:100}));
    assert_eq!(layout.nearest(Point{x:1920,y:100}),(1,Point{x:1920,y:100}));
    assert_eq!(layout.nearest(Point{x:100,y:1599}),(0,Point{x:100,y:1279}));
    assert_eq!(layout.nearest(Point{x:1900,y:1500}),(1,Point{x:1920,y:1500}));
    assert_eq!(layout.nearest(Point{x:i32::MIN,y:i32::MIN}),(0,Point{x:0,y:0}));
    assert!(Layout::new(&[]).is_err());
    assert!(Layout::new(&[outputs[0],outputs[0]]).is_err());
    assert!(Layout::new(&[Rect{x:i32::MAX,y:0,width:1,height:1}]).is_err());
}
#[test]
fn desktop_pointer_never_enters_missing_monitor_pixels() {
    let mut desktop=Desktop::new(1920,1280).unwrap();
    desktop.configure_outputs(&monitors()).unwrap();
    desktop.batch(&[Event::Absolute{axis:Axis::X,position:0},Event::Absolute{axis:Axis::Y,position:65535}]);
    assert_eq!(desktop.pointer(),Some(Point{x:0,y:1279}));
    desktop.batch(&[Event::Absolute{axis:Axis::X,position:65535}]);
    assert_eq!(desktop.pointer(),Some(Point{x:4479,y:1599}));
    let before=desktop.output_layout().clone();
    assert!(desktop.configure_outputs(&[]).is_err());assert_eq!(desktop.output_layout(),&before);
    desktop.configure_outputs(&[Rect{x:0,y:0,width:4480,height:1600}]).unwrap();
    assert_eq!(desktop.pointer(),None);
}

#[test]
fn windows_choose_visible_monitor_and_new_windows_follow_focus() {
    use aluminos_desktop::shell::{active_output,fit_on_output};
    let mut desktop=Desktop::new(4480,1600).unwrap();desktop.configure_outputs(&monitors()).unwrap();
    let layout=desktop.output_layout();
    assert_eq!(layout.for_rect(Rect{x:1800,y:50,width:800,height:600}),1);
    assert_eq!(layout.for_rect(Rect{x:1600,y:50,width:640,height:600}),0);
    assert_eq!(layout.for_rect(Rect{x:200,y:1400,width:100,height:100}),0);
    assert_eq!(active_output(&desktop),monitors()[0]);
    let window=desktop.add_window(Rect{x:2100,y:80,width:800,height:600},aluminos_scene::Color::rgba(0,0,0,255)).unwrap();
    desktop.focus_window(window).unwrap();assert_eq!(active_output(&desktop),monitors()[1]);
    let fitted=fit_on_output(Rect{x:1900,y:0,width:9000,height:9000},active_output(&desktop)).unwrap();
    assert_eq!(fitted,Rect{x:1920,y:0,width:2560,height:1560});
    let offset=fit_on_output(Rect{x:4100,y:1500,width:800,height:600},Rect{x:1920,y:200,width:2560,height:1400}).unwrap();
    assert_eq!(offset,Rect{x:3680,y:960,width:800,height:600});
}

#[test]
fn damage_marks_only_intersecting_outputs_and_both_sides_of_a_move() {
    use aluminos_desktop::outputs::Layout;
    use aluminos_scene::Rect;
    let r=|x,y,width,height|Rect{x,y,width,height};
    let layout=Layout::new(&[r(0,0,100,100),r(100,0,80,60)]).unwrap();
    for (damage,expected) in [
        (vec![r(120,10,10,10)],[false,true]),
        (vec![r(90,10,10,10)],[true,false]),
        (vec![r(90,10,20,10)],[true,true]),
        (vec![r(90,10,10,10),r(120,10,10,10)],[true,true]),
        (vec![r(120,70,10,10)],[false,false]),
        (vec![r(90,10,0,10)],[false,false]),
        (vec![r(i32::MAX,0,u32::MAX,1)],[false,false]),
    ] {assert_eq!([layout.damaged(0,&damage),layout.damaged(1,&damage)],expected);}
}

#[test]
fn relative_pointer_initializes_and_can_leave_screen_edges() {
    let mut d=Desktop::new(1280,720).unwrap();
    d.batch(&[Event::Relative{axis:Axis::X,delta:10},Event::Relative{axis:Axis::Y,delta:-20}]);
    assert_eq!(d.pointer(),Some(Point{x:650,y:340}));
    d.batch(&[Event::Relative{axis:Axis::X,delta:i32::MAX}]);
    assert_eq!(d.pointer(),Some(Point{x:1279,y:340}));
    d.batch(&[Event::Relative{axis:Axis::X,delta:-100}]);
    assert_eq!(d.pointer(),Some(Point{x:1179,y:340}));
}

#[test]
fn horizontal_layout_preserves_connector_order_and_coordinate_limits() {
    let layout = Layout::horizontal(&[(1920,1280),(2560,1600)]).unwrap();
    assert_eq!(layout.outputs(), monitors());
    assert_eq!(layout.extent(), (4480,1600));
    for invalid in [&[][..], &[(0,1)], &[(1,0)], &[(i32::MAX as u32,1),(1,1)], &[(1,u32::MAX)]] {
        assert!(Layout::horizontal(invalid).is_err());
    }
}

#[test]
fn switching_workspace_retires_input_and_pixels_only_on_the_selected_monitor() {
    use aluminos_desktop::Desktop;
    use aluminos_scene::{Color, Frame, Rect};

    let mut desktop = Desktop::new(400, 180).unwrap();
    let left = Rect { x: 0, y: 0, width: 200, height: 180 };
    let right = Rect { x: 200, ..left };
    desktop.configure_outputs(&[left, right]).unwrap();
    let red = Color::rgba(220, 0, 0, 255);
    let bounds = Rect { x: 10, y: 10, width: 100, height: 100 };
    let first = desktop.add_window(bounds, red).unwrap();
    let other = desktop.add_window(Rect { x: 210, ..bounds }, red).unwrap();
    desktop.focus_window(first).unwrap();
    let mut frame = Frame::new(400, 180, 1600).unwrap();
    desktop.render(&mut frame);
    let start = 80 * frame.stride() + 30 * 4;
    let original = frame.bytes()[start..start + 4].to_vec();

    desktop.switch_workspace(0, 2).unwrap();
    desktop.render(&mut frame);
    assert_ne!(&frame.bytes()[start..start + 4], original.as_slice());
    assert_eq!(desktop.input_window_ids().collect::<Vec<_>>(), vec![other]);
    assert!(desktop.focus_window(first).is_err());
    let second = desktop.add_window(bounds, red).unwrap();
    assert_eq!(desktop.window_workspace(second), Some(2));

    desktop.switch_workspace(0, 1).unwrap();
    desktop.render(&mut frame);
    assert_eq!(&frame.bytes()[start..start + 4], original.as_slice());
    assert_eq!(desktop.focused(), Some(first));
    assert_eq!(desktop.input_bounds(second), None);
    assert_eq!(desktop.input_bounds(other), desktop.bounds(other));
}

#[test]
fn merged_tabs_share_geometry_and_survive_selection_detach_and_close() {
    use aluminos_scene::Color;
    let mut desktop = Desktop::new(480, 320).unwrap();
    let bounds = Rect { x: 32, y: 40, width: 180, height: 140 };
    let a = desktop.add_window(bounds, Color::rgba(220, 0, 0, 255)).unwrap();
    let b = desktop.add_window(Rect { x: 240, ..bounds }, Color::rgba(0, 220, 0, 255)).unwrap();
    desktop.merge_groups(b, a).unwrap();
    let group = desktop.window_group(a).unwrap().id;
    assert_eq!(desktop.window_group(b).unwrap().tabs(), &[a, b]);
    assert_eq!(desktop.input_window_ids().collect::<Vec<_>>(), vec![b]);
    assert_eq!(desktop.input_bounds(b), Some(bounds));
    desktop.select_group_tab(a).unwrap();
    assert_eq!(desktop.input_window_ids().collect::<Vec<_>>(), vec![a]);
    desktop.detach_group_tab(a).unwrap();
    assert_eq!(desktop.input_window_ids().count(), 2);
    assert_eq!(desktop.window_group(b).unwrap().id, group);
    assert_ne!(desktop.window_group(a).unwrap().id, group);
    desktop.merge_groups(a, b).unwrap();
    desktop.remove_window(a).unwrap();
    assert_eq!(desktop.window_group(b).unwrap().id, group);
    assert_eq!(desktop.input_bounds(b), Some(bounds));
    assert_eq!(desktop.focused(), Some(b));
}

#[test]
fn detaching_the_active_tab_after_moving_a_group_preserves_its_workspace() {
    use aluminos_scene::Color;
    let mut desktop = Desktop::new(480, 320).unwrap();
    let bounds = Rect { x: 32, y: 40, width: 180, height: 140 };
    let a = desktop.add_window(bounds, Color::rgba(220,0,0,255)).unwrap();
    let b = desktop.add_window(Rect { x: 250, ..bounds }, Color::rgba(0,220,0,255)).unwrap();
    desktop.merge_groups(b, a).unwrap();
    let moved = Rect { x: 160, y: 80, ..bounds };
    desktop.set_bounds(b, moved).unwrap();
    desktop.move_focused_to_workspace(0, 3).unwrap();
    assert_eq!(desktop.window_workspace(a), Some(3));
    desktop.detach_group_tab(b).unwrap();
    assert_eq!(desktop.window_workspace(a), Some(3));
    assert_eq!(desktop.input_bounds(a), Some(moved));
    desktop.switch_workspace(0, 1).unwrap();
    assert_eq!(desktop.input_window_ids().count(), 0);
}

#[test]
fn closing_active_tab_on_hidden_workspace_preserves_group_placement_and_focus() {
    use aluminos_scene::Color;
    let mut desktop = Desktop::new(480, 320).unwrap();
    let bounds = Rect { x: 32, y: 40, width: 180, height: 140 };
    let color = Color::rgba(100, 100, 100, 255);
    let first = desktop.add_window(bounds, color).unwrap();
    let second = desktop.add_window(bounds, color).unwrap();
    desktop.merge_groups(second, first).unwrap();
    desktop.move_focused_to_workspace(0, 3).unwrap();
    let moved = Rect { x: 160, y: 80, ..bounds };
    desktop.set_bounds(second, moved).unwrap();
    desktop.switch_workspace(0, 1).unwrap();
    let foreground = desktop.add_window(bounds, color).unwrap();
    desktop.focus_window(foreground).unwrap();
    desktop.remove_window(second).unwrap();
    assert_eq!(desktop.focused(), Some(foreground));
    assert_eq!(desktop.window_workspace(first), Some(3));
    assert!(desktop.input_bounds(first).is_none());
    desktop.switch_workspace(0, 3).unwrap();
    assert_eq!(desktop.input_bounds(first), Some(moved));
}

#[test]
fn thirds_layout_uses_horizontal_bands_on_the_selected_output() {
    use aluminos_desktop::tiling::Opening;
    let area = Rect { x: 400, y: 120, width: 320, height: 306 };
    for (slot, (y, height)) in [(128, 91), (227, 91), (326, 92)].into_iter().enumerate() {
        assert_eq!(Opening::Thirds.group_bounds(area, Some(slot as u8), 8),
            Some(Rect { x: 408, y, width: 304, height }));
    }
    assert_eq!(Opening::Full.group_bounds(area, None, 8), Some(area));
    assert_eq!(Opening::Floating.group_bounds(area, None, 8), None);
}

#[test]
fn opening_a_fourth_window_in_thirds_appends_to_the_last_group() {
    use aluminos_desktop::tiling::Opening;
    use aluminos_scene::Color;
    let mut desktop = Desktop::new(480, 360).unwrap();
    let bounds = Rect { x: 16, y: 16, width: 200, height: 100 };
    desktop.set_workspace_opening(0, 1, Opening::Thirds).unwrap();
    let windows = [(); 4].map(|_| desktop.add_window(bounds, Color::rgba(0, 0, 0, 255)).unwrap());
    assert_eq!(desktop.input_window_ids().count(), 3);
    let last = desktop.window_group(windows[3]).unwrap();
    assert_eq!(last.tabs(), &windows[2..]);
    assert_eq!(last.third, Some(2));
    assert_eq!(last.active(), windows[3]);
    desktop.switch_workspace(0, 2).unwrap();
    let floating = desktop.add_window(bounds, Color::rgba(0, 0, 0, 255)).unwrap();
    assert_eq!(desktop.input_bounds(floating), Some(bounds));
}

#[test]
fn taskbar_minimize_and_select_restore_the_chosen_group_member() {
    use aluminos_scene::Color;
    let mut desktop = Desktop::new(480, 360).unwrap();
    let bounds = Rect { x: 16, y: 16, width: 200, height: 100 };
    let [behind, first, second] = [(); 3].map(|_| desktop.add_window(bounds, Color::rgba(0, 0, 0, 255)).unwrap());
    desktop.merge_groups(second, first).unwrap();
    desktop.minimize_group(second).unwrap();
    assert_eq!(desktop.focused(), Some(behind));
    assert_eq!(desktop.input_window_ids().collect::<Vec<_>>(), vec![behind]);
    desktop.switch_workspace(0, 2).unwrap();
    desktop.switch_workspace(0, 1).unwrap();
    assert!(desktop.window_group(first).unwrap().hidden);
    desktop.select_group_tab(first).unwrap();
    assert_eq!(desktop.focused(), Some(first));
    assert!(!desktop.window_group(first).unwrap().hidden);
    assert_eq!(desktop.input_window_ids().collect::<Vec<_>>(), vec![behind, first]);
}

#[test]
fn show_desktop_restores_only_groups_hidden_by_the_panel() {
    use aluminos_scene::Color;
    let mut desktop = Desktop::new(480, 360).unwrap();
    let bounds = Rect { x: 16, y: 16, width: 200, height: 100 };
    let [first, minimized, top] = [(); 3].map(|_| desktop.add_window(bounds, Color::rgba(0, 0, 0, 255)).unwrap());
    desktop.minimize_group(minimized).unwrap();
    desktop.focus_window(top).unwrap();
    desktop.toggle_show_desktop(0).unwrap();
    assert_eq!(desktop.input_window_ids().count(), 0);
    assert_eq!(desktop.focused(), None);
    desktop.toggle_show_desktop(0).unwrap();
    assert_eq!(desktop.input_window_ids().collect::<Vec<_>>(), vec![first, top]);
    assert_eq!(desktop.focused(), Some(top));
    assert!(desktop.window_group(minimized).unwrap().hidden);
}

#[test]
fn restore_size_after_switching_tabs_uses_the_groups_original_bounds() {
    use aluminos_scene::Color;
    let mut desktop = Desktop::new(480, 360).unwrap();
    let bounds = Rect { x: 20, y: 30, width: 200, height: 160 };
    let [first, second] = [(); 2].map(|_| {
        let window = desktop.add_window(bounds, Color::rgba(0, 0, 0, 255)).unwrap();
        desktop.set_resizable(window, true).unwrap();
        window
    });
    desktop.merge_groups(second, first).unwrap();
    desktop.set_maximized(second, true).unwrap();
    let area = aluminos_desktop::shell::work_area(desktop.output_layout().outputs()[0]).unwrap();
    assert_eq!(desktop.input_bounds(second), Some(area));
    desktop.select_group_tab(first).unwrap();
    assert!(desktop.is_maximized(first));
    desktop.set_maximized(first, false).unwrap();
    assert_eq!(desktop.input_bounds(first), Some(bounds));
    assert!(!desktop.is_maximized(second));
}

#[test]
fn tab_and_workspace_damage_stays_on_the_affected_display() {
    use aluminos_scene::{Color, Frame};
    let mut desktop = Desktop::new(640, 240).unwrap();
    let left = Rect { x: 0, y: 0, width: 320, height: 240 };
    desktop.configure_outputs(&[left, Rect { x: 320, ..left }]).unwrap();
    let bounds = Rect { x: 12, y: 44, width: 110, height: 100 };
    let a = desktop.add_window(bounds, Color::rgba(160, 0, 0, 255)).unwrap();
    let b = desktop.add_window(Rect { x: 160, ..bounds }, Color::rgba(0, 160, 0, 255)).unwrap();
    let mut frame = Frame::new(640, 240, 640 * 4).unwrap();
    desktop.render_pending(&mut frame).unwrap();
    desktop.merge_groups(b, a).unwrap();
    let damage = desktop.render_pending(&mut frame).unwrap();
    assert!(desktop.output_layout().damaged(0, &damage));
    assert!(!desktop.output_layout().damaged(1, &damage));
    desktop.select_group_tab(a).unwrap();
    let damage = desktop.render_pending(&mut frame).unwrap();
    assert!(desktop.output_layout().damaged(0, &damage));
    assert!(!desktop.output_layout().damaged(1, &damage));
    desktop.switch_workspace(0, 2).unwrap();
    let damage = desktop.render_pending(&mut frame).unwrap();
    assert!(desktop.output_layout().damaged(0, &damage));
    assert!(!desktop.output_layout().damaged(1, &damage));
}

#[test]
fn desktop_batch_rolls_back_policy_geometry_focus_and_revision() {
    use aluminos_desktop::{DesktopCommand, tiling::Opening};
    use aluminos_scene::Color;
    let mut desktop = Desktop::new(480, 320).unwrap();
    let bounds = Rect { x: 20, y: 30, width: 140, height: 110 };
    let window = desktop.add_window(bounds, Color::rgba(100, 0, 0, 255)).unwrap();
    let mut revision = 9;
    let commands = [
        DesktopCommand::Switch { output: 0, slot: 2 },
        DesktopCommand::Opening { output: 0, slot: 2, value: Opening::Thirds },
        DesktopCommand::Detach(window),
    ];
    assert!(desktop.apply_batch(1, &mut revision, 9, &commands).is_err());
    assert_eq!(revision, 9);
    assert_eq!(desktop.input_bounds(window), Some(bounds));
    assert_eq!(desktop.active_workspace(0), 1);
    assert_eq!(desktop.workspace_opening(0, 2), Opening::Floating);
    assert!(desktop.apply_batch(1, &mut revision, 8, &commands[..2]).is_err());
    desktop.apply_batch(1, &mut revision, 9, &commands[..2]).unwrap();
    assert_eq!(revision, 10);
    assert_eq!(desktop.active_workspace(0), 2);
    assert_eq!(desktop.workspace_opening(0, 2), Opening::Thirds);
}

#[test]
fn transfer_all_tabs_to_inactive_space_on_another_output() {
    use aluminos_desktop::DesktopCommand;
    use aluminos_scene::Color;
    let mut desktop = Desktop::new(800, 300).unwrap();
    let left = Rect { x: 0, y: 0, width: 400, height: 300 };
    desktop.configure_outputs(&[left, Rect { x: 400, ..left }]).unwrap();
    let origin = Rect { x: 30, y: 60, width: 160, height: 120 };
    let a = desktop.add_window(origin, Color::rgba(100,0,0,255)).unwrap();
    let b = desktop.add_window(origin, Color::rgba(0,100,0,255)).unwrap();
    desktop.merge_groups(b, a).unwrap();
    let group = desktop.window_group(a).unwrap().id;
    let mut revision = 1;
    desktop.apply_batch(1, &mut revision, 1, &[DesktopCommand::Transfer { group, output: 1, slot: 2 }]).unwrap();
    assert_eq!(desktop.input_window_ids().count(), 0);
    assert_eq!(desktop.active_workspace(1), 1);
    desktop.switch_workspace(1, 2).unwrap();
    let destination = Rect { x: origin.x + 400, ..origin };
    assert_eq!(desktop.input_bounds(b), Some(destination));
    desktop.select_group_tab(a).unwrap();
    assert_eq!(desktop.input_bounds(a), Some(destination));
    assert_eq!(desktop.window_group(a).unwrap().tabs(), &[a, b]);
}

#[test]
fn workspace_names_follow_transaction_revision_and_unicode_validation() {
    use aluminos_desktop::DesktopCommand::Rename;
    let mut desktop = Desktop::new(480, 320).unwrap();
    let mut revision = 2;
    let rename = |name| Rename { output: 0, slot: 2, name };
    desktop.apply_batch(1, &mut revision, 2, &[rename("  Документы  ")]).unwrap();
    assert_eq!(desktop.workspace_name(0, 2), Some("Документы"));
    assert!(desktop.apply_batch(1, &mut revision, 3, &[rename("Other"), rename("a\nb")]).is_err());
    assert_eq!(desktop.workspace_name(0, 2), Some("Документы"));
    assert_eq!(revision, 3);
}

#[test]
fn workspace_wallpapers_validate_and_roll_back_together() {
    use aluminos_desktop::DesktopCommand::Wallpaper;
    let mut desktop = Desktop::new(480, 320).unwrap();
    let mut revision = 1;
    let image = |slot, image| Wallpaper { output: 0, slot, image };
    desktop.apply_batch(1, &mut revision, 1, &[image(1, "forest.webp"), image(2, "~/lake.PNG")]).unwrap();
    assert!(desktop.apply_batch(1, &mut revision, 2, &[image(1, "/home/night.jpg"), image(2, "relative/lake.png")]).is_err());
    assert_eq!(desktop.workspace_wallpaper(0, 1), Some("forest.webp"));
    assert_eq!(desktop.workspace_wallpaper(0, 2), Some("~/lake.PNG"));
    assert_eq!(revision, 2);
}

#[test]
fn moving_focused_group_keeps_inactive_tabs_on_destination_workspace() {
    use aluminos_scene::Color;
    let mut desktop = Desktop::new(480, 320).unwrap();
    let bounds = Rect { x: 30, y: 60, width: 180, height: 130 };
    let a = desktop.add_window(bounds, Color::rgba(100, 0, 0, 255)).unwrap();
    let b = desktop.add_window(bounds, Color::rgba(0, 100, 0, 255)).unwrap();
    desktop.merge_groups(b, a).unwrap();
    desktop.focus_window(b).unwrap();
    desktop.move_focused_to_workspace(0, 3).unwrap();
    assert_eq!(desktop.focused(), Some(b));
    desktop.select_group_tab(a).unwrap();
    assert_eq!(desktop.input_bounds(a), Some(bounds));
    desktop.switch_workspace(0, 1).unwrap();
    assert_eq!(desktop.input_window_ids().count(), 0);
    desktop.switch_workspace(0, 3).unwrap();
    assert_eq!(desktop.input_bounds(a), Some(bounds));
}

#[test]
fn transfer_into_occupied_thirds_joins_last_group_on_inactive_workspace() {
    use aluminos_desktop::{tiling::Opening, DesktopCommand};
    use aluminos_scene::Color;
    let mut desktop = Desktop::new(480, 360).unwrap();
    let bounds = Rect { x: 16, y: 16, width: 200, height: 100 };
    let color = Color::rgba(100, 0, 0, 255);
    desktop.set_workspace_opening(0, 1, Opening::Thirds).unwrap();
    let [_, _, last] = [(); 3].map(|_| desktop.add_window(bounds, color).unwrap());
    let destination = desktop.input_bounds(last).unwrap();
    desktop.switch_workspace(0, 2).unwrap();
    let [first, active] = [(); 2].map(|_| desktop.add_window(bounds, color).unwrap());
    desktop.merge_groups(active, first).unwrap();
    let group = desktop.window_group(active).unwrap().id;
    let mut revision = 1;
    desktop.apply_batch(1, &mut revision, 1, &[DesktopCommand::Transfer { group, output: 0, slot: 1 }]).unwrap();
    assert_eq!(desktop.input_window_ids().count(), 0);
    desktop.switch_workspace(0, 1).unwrap();
    assert_eq!(desktop.input_window_ids().count(), 3);
    assert_eq!(desktop.window_group(last).unwrap().tabs(), &[last, first, active]);
    assert_eq!(desktop.input_bounds(active), Some(destination));
}
