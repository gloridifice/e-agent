use super::*;

const AREA: Rect = Rect {
    x: 8.0,
    y: 52.0,
    w: 1608.0,
    h: 900.0,
};

fn drop_at(dock: Option<Id>, zone: Zone) -> DropTarget {
    DropTarget {
        dock,
        zone,
        hint: Rect::default(),
    }
}

fn rect(layout: &Layout, dock: Id) -> Rect {
    layout
        .geometry(AREA)
        .docks
        .into_iter()
        .find(|&(id, _)| id == dock)
        .unwrap()
        .1
}

#[test]
fn terminal_splits_the_focused_dock_then_reuses_it_even_when_folded() {
    for (width, right) in [(999., false), (1000., true)] {
        let mut layout = Layout::new(vec![1]);
        let main = layout.focused();
        let grip = layout.geometry(AREA).grips[0];
        layout.resize(grip.id, AREA, AREA.x + AREA.w - width - 4., 0.);
        assert_eq!(rect(&layout, main).w, width);
        layout.open_terminal(2, AREA, |_| false);
        let terminal = layout.focused();
        let split = rect(&layout, terminal);
        let remaining = rect(&layout, main);
        if right {
            assert_eq!(split.x, remaining.x + remaining.w + 8.);
            assert_eq!(split.w, ((width - 8.) * 0.45).round());
        } else {
            assert_eq!(split.y, remaining.y + remaining.h + 8.);
            assert_eq!(split.h, ((AREA.h - 8.) * 0.35).round());
        }
        layout.toggle_fold(terminal);
        layout.focus(main);
        layout.open_terminal(3, AREA, |key| key == 2);
        assert_eq!(layout.focused(), terminal);
        let dock = layout.dock(terminal).unwrap();
        assert_eq!(dock.tabs, [2, 3]);
        assert_eq!(dock.active, 3);
        assert!(layout.valid());
        layout.close(2);
        layout.close(3);
        assert_eq!(rect(&layout, main).w, width);
    }
}

#[test]
fn sidebar_alignment_requires_one_column_across_the_entire_workspace() {
    let mut layout = Layout::new(vec![1, 2, 3, 4]);
    let main = layout.focused();
    let projects = layout.docks()[0].id;
    assert!(layout.single_column_beside_projects());
    layout.toggle_fold(projects);
    assert!(!layout.single_column_beside_projects());
    layout.toggle_fold(projects);
    layout.toggle_max(main);
    assert!(!layout.single_column_beside_projects());
    layout.toggle_max(main);
    for (tab, target) in [(2, Some(main)), (3, None)] {
        layout.move_tabs(main, Some(tab), drop_at(target, Zone::Bottom));
        assert!(layout.single_column_beside_projects());
    }
    layout.move_tabs(main, Some(4), drop_at(Some(main), Zone::Right));
    assert!(!layout.single_column_beside_projects());
    layout.close(4);
    assert!(layout.single_column_beside_projects());
    layout.move_tabs(projects, None, drop_at(None, Zone::Right));
    assert!(!layout.single_column_beside_projects());
}

#[test]
fn reorder_then_merge_a_nested_group_keeps_selection_and_reclaims_the_split() {
    let mut layout = Layout::new(vec![1, 2, 3, 4]);
    let main = layout.focused();
    layout.move_tabs(main, Some(1), drop_at(Some(main), Zone::Insert(3)));
    assert_eq!(layout.dock(main).unwrap().tabs, [2, 3, 1, 4]);
    layout.move_tabs(main, Some(3), drop_at(Some(main), Zone::Bottom));
    let bottom = layout.focused();
    layout.move_tabs(main, Some(4), drop_at(Some(bottom), Zone::Center));
    assert_eq!(layout.dock(bottom).unwrap().tabs, [3, 4]);
    assert_eq!(
        rect(&layout, bottom).y,
        AREA.y + rect(&layout, main).h + 8.0
    );

    layout.move_tabs(bottom, None, drop_at(Some(main), Zone::Insert(1)));
    assert_eq!(layout.dock(main).unwrap().tabs, [2, 3, 4, 1]);
    assert_eq!(layout.dock(main).unwrap().active, 4);
    assert_eq!(layout.focused(), main);
    assert!(layout.dock(bottom).is_none());
    assert_eq!(rect(&layout, main).h, AREA.h);
    layout.close(4);
    assert_eq!(layout.dock(main).unwrap().active, 1);
    assert!(layout.valid());
}

#[test]
fn stale_drops_and_self_splits_do_not_detach_or_reorder_tabs() {
    let mut layout = Layout::new(vec![1, 2]);
    let main = layout.focused();
    layout.move_tabs(main, Some(2), drop_at(Some(main), Zone::Right));
    let closed = layout.focused();
    layout.close(2);
    layout.toggle_max(main);
    let before = serde_json::to_value(&layout).unwrap();
    layout.move_tabs(main, Some(1), drop_at(Some(closed), Zone::Left));
    layout.move_tabs(main, Some(2), drop_at(None, Zone::Bottom));
    layout.move_tabs(main, None, drop_at(None, Zone::Center));
    layout.move_tabs(main, Some(1), drop_at(Some(main), Zone::Top));
    layout.close(PROJECTS);
    assert_eq!(serde_json::to_value(&layout).unwrap(), before);
}

#[test]
fn workspace_drop_wraps_the_root_and_rechecks_fold_eligibility() {
    let mut layout = Layout::new(vec![1, 2]);
    let main = layout.focused();
    let projects = layout.docks()[0].id;
    layout.toggle_fold(projects);
    assert_eq!(layout.dock(projects).unwrap().folded, Some(Edge::Left));
    assert!(layout.geometry(AREA).grips.is_empty());
    layout.toggle_fold(main);
    assert_eq!(layout.dock(main).unwrap().folded, None);

    let edge = layout.target(AREA, AREA.x + 2.0, 400.0).unwrap();
    assert_eq!((edge.dock, edge.zone), (None, Zone::Left));
    layout.move_tabs(main, Some(2), edge);
    let left = layout.focused();
    assert_eq!(rect(&layout, left).x, AREA.x);
    assert_eq!(layout.dock(projects).unwrap().folded, None);
    layout.toggle_fold(projects);
    assert_eq!(layout.dock(projects).unwrap().folded, None);
    layout.toggle_fold(left);
    assert_eq!(layout.focused(), main);
    layout.toggle_max(main);
    assert_eq!(layout.geometry(AREA).docks, [(main, AREA)]);
    layout.open(2, Some(main));
    assert_eq!(layout.maximized(), None);
    assert_eq!(layout.focused(), left);
    assert_eq!(layout.dock(left).unwrap().folded, None);
    assert_eq!(layout.dock(main).unwrap().tabs, [1]);
    assert!(layout.valid());
}

#[test]
fn nested_resize_and_hit_testing_use_the_same_absolute_geometry_after_restore() {
    let mut layout = Layout::new(vec![1, 2, 3]);
    let main = layout.focused();
    let grip = layout.geometry(AREA).grips[0];
    assert!(grip.vertical);
    layout.resize(grip.id, AREA, 412.0, 0.0);
    let target = layout.target(AREA, 1580.0, 400.0).unwrap();
    assert_eq!((target.dock, target.zone), (Some(main), Zone::Right));
    layout.move_tabs(main, Some(2), target);
    let right = layout.focused();
    let inner = layout
        .geometry(AREA)
        .grips
        .into_iter()
        .find(|g| g.id != grip.id)
        .unwrap();
    layout.resize(inner.id, AREA, 920.0, 0.0);
    layout.move_tabs(main, Some(3), drop_at(Some(right), Zone::Top));
    let top = layout.focused();
    let horizontal = layout
        .geometry(AREA)
        .grips
        .into_iter()
        .find(|g| !g.vertical)
        .unwrap();
    layout.resize(horizontal.id, AREA, 0.0, 356.0);
    layout.toggle_fold(top);
    assert_eq!(layout.dock(top).unwrap().folded, Some(Edge::Top));

    let mut restored: Layout =
        serde_json::from_slice(&serde_json::to_vec(&layout).unwrap()).unwrap();
    assert!(restored.valid());
    assert_eq!(rect(&restored, top).h, 10.0);
    restored.toggle_fold(top);
    assert_eq!(
        rect(&restored, top),
        Rect {
            x: 924.0,
            y: 52.0,
            w: 692.0,
            h: 300.0
        }
    );
    assert_eq!(rect(&restored, main).x, 416.0);
    assert!(restored.target(AREA, 920.0, 400.0).is_none());
    let center = restored.target(AREA, 1200.0, 650.0).unwrap();
    assert_eq!((center.dock, center.zone), (Some(right), Zone::Center));
    let narrow = Rect { w: 480.0, ..AREA };
    assert_eq!(restored.geometry(narrow).docks, [(top, narrow)]);
    restored.move_tabs(top, None, drop_at(None, Zone::Bottom));
    assert_eq!(rect(&restored, top).w, AREA.w);
    assert!(restored.valid());
}

#[test]
fn closing_the_last_session_recovers_a_folded_project_and_open_recreates_the_split() {
    let mut layout = Layout::new(vec![1]);
    let projects = layout.docks()[0].id;
    layout.toggle_fold(projects);
    layout.toggle_max(layout.focused());
    layout.close(1);
    assert_eq!(layout.focused(), projects);
    assert_eq!(layout.maximized(), None);
    assert_eq!(layout.geometry(AREA).docks, [(projects, AREA)]);
    layout.open(2, None);
    assert!(rect(&layout, projects).x < rect(&layout, layout.focused()).x);
    assert!(layout.valid());
}

#[test]
fn invalid_saved_tree_cannot_alias_tabs_or_hit_regions() {
    use serde_json::json;
    let saved = serde_json::to_value(Layout::new(vec![1, 2])).unwrap();
    for (path, value) in [
        ("/root/Split/children/0/Dock/tabs", json!([0, 1])),
        ("/root/Split/children/1/Dock/tabs", json!([])),
        ("/root/Split/children/1/Dock/active", json!(3)),
        ("/root/Split/children/0/Dock/folded", json!("Right")),
        ("/root/Split/ratio", json!(1.0)),
        ("/root/Split/id", saved["focused"].clone()),
        ("/focused", json!(999)),
    ] {
        let mut bad = saved.clone();
        *bad.pointer_mut(path).unwrap() = value;
        let decoded: Layout = serde_json::from_value(bad).unwrap();
        assert!(!decoded.valid(), "{path}");
    }
}
