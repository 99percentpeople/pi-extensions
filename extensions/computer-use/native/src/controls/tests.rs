use super::*;
use serde_json::json;
use std::cell::Cell;

fn checkbox() -> Item {
    Item {
        role: "ControlType.CheckBox".into(),
        name: "Preview".into(),
        automation_id: "id".into(),
        enabled: true,
        bounds: Some(Rect {
            x: -9,
            y: 1,
            width: 10,
            height: 5,
        }),
        operations: vec![Operation::Toggle],
        toggle: Some(Toggle::Off),
        ..Item::default()
    }
}
fn selector() -> Selector {
    serde_json::from_value(
        json!({"name":"Preview","automationId":"id","role":"ControlType.CheckBox","toggle":"Off"}),
    )
    .unwrap()
}

#[test]
fn reference_matches_powershell_utf16_lengths_empty_fields_and_boolean_strings() {
    // Vectors from the script's DesktopNative.ElementRef([string[]]...).
    let mut item = checkbox();
    item.bind("123", 42, "1.-2.3", "Box");
    let id = "uia:dab153bd381e4f6945f7aa90";
    assert_eq!(
        item.verify(id, Operation::Toggle).unwrap(),
        item.bounds.unwrap()
    );
    assert!(item.verify(id, Operation::Invoke).is_err());
    item.toggle = Some(Toggle::On);
    item.bind("123", 42, "1.-2.3", "Box");
    assert!(item.verify(id, Operation::Toggle).is_err());
    item.toggle = Some(Toggle::Off);
    item.selected = Some(false);
    item.operations = vec![Operation::Invoke, Operation::Toggle, Operation::Select];
    item.bind("123", 42, "1.-2.3", "Box");
    assert_eq!(
        item.element.as_deref(),
        Some("uia:d15a87111c7b2a3e51e61252")
    );
    let mut button = Item {
        role: "ControlType.Button".into(),
        automation_id: String::new(),
        name: "A😀:B".into(),
        toggle: None,
        operations: vec![Operation::Invoke],
        ..checkbox()
    };
    button.bind("123", 42, "1.-2.3", "Button");
    assert_eq!(
        button.element.as_deref(),
        Some("uia:af137ca1a4a188be024d8d89")
    );
}

#[test]
fn missing_state_runtime_visibility_or_permission_never_grants_operations() {
    for mut item in [
        Item {
            enabled: false,
            ..checkbox()
        },
        Item {
            bounds: None,
            ..checkbox()
        },
        Item {
            toggle: None,
            ..checkbox()
        },
        Item {
            operations: vec![Operation::Select],
            ..checkbox()
        },
    ] {
        item.bind("123", 42, "1.2", "Box");
        assert!(item.element.is_none());
        assert!(item.for_display().operations.is_empty());
    }
    let mut item = checkbox();
    item.bind("123", 42, "", "Box");
    assert!(item.element.is_none());
    item.name = "a".repeat(159) + "😀";
    item.automation_id = "b".repeat(161);
    let display = serde_json::to_value(item.for_display()).unwrap();
    assert_eq!(display["name"], "a".repeat(159));
    for key in ["automationId", "operations", "element", "selected"] {
        assert!(display.get(key).is_none());
    }
}

#[test]
fn selectors_require_exact_identity_and_explicit_state() {
    for bad in [
        json!({}),
        json!({"role":"ControlType.Button"}),
        json!({"name":" "}),
        json!({"name":"😀".repeat(81)}),
        json!({"name":"A","role":"Button"}),
        json!({"automationId":"x","value":"no"}),
        json!({"name":"n","toggle":"Unknown"}),
    ] {
        if let Ok(s) = serde_json::from_value::<Selector>(bad) {
            assert!(s.validate(false).is_err());
        }
    }
    let mut s = selector();
    assert!(s.validate(false).is_err());
    s.validate(true).unwrap();
    assert!(s.matches("ControlType.CheckBox", "id", "Preview"));
    assert!(!s.matches("ControlType.CheckBox", "id", "preview"));
    assert!(!s.matches("ControlType.CheckBox", "id2", "Preview"));
    s.selected = Some(false);
    assert!(!s.state(&checkbox()));
    s.toggle = None;
    s.selected = None;
    s.validate(false).unwrap();
    assert!(s.validate(true).is_err());
}

// Node 0 is the root. All remaining nodes are either siblings or a deep chain.
#[derive(Default)]
struct Fixture {
    last: usize,
    deep: bool,
    password: Option<usize>,
    unknown: bool,
    reads: Cell<usize>,
    stopped: bool,
    virtualized: bool,
}
impl Provider for Fixture {
    type Node = usize;
    fn virtualization_possible(&self) -> bool {
        self.virtualized
    }
    fn live(&self) -> Result<()> {
        ensure!(!self.stopped, "stopped");
        Ok(())
    }
    fn password(&self, n: &usize) -> Result<bool> {
        ensure!(!self.unknown, "unknown");
        Ok(self.password == Some(*n))
    }
    fn item(&self, n: &usize, depth: u8, filter: Option<&Selector>) -> Result<Option<Item>> {
        assert_ne!(self.password, Some(*n));
        self.reads.set(self.reads.get() + 1);
        let mut item = checkbox();
        item.depth = depth;
        if *n == 0 {
            item.bounds = None;
        }
        if *n == 250 {
            item.name = "Late cell".into();
        }
        if *n == 2 {
            item.toggle = Some(Toggle::On);
        }
        if filter.is_some_and(|s| !s.matches(&item.role, &item.automation_id, &item.name)) {
            return Ok(None);
        }
        item.bind("123", 42, "1.-2.3", "Box");
        Ok(Some(item))
    }
    fn first_child(&self, n: &usize) -> Result<Option<usize>> {
        assert_ne!(self.password, Some(*n));
        Ok(((*n == 0 || self.deep) && *n < self.last).then_some(n + 1))
    }
    fn next_sibling(&self, n: &usize) -> Result<Option<usize>> {
        Ok((!self.deep && *n < self.last).then_some(n + 1))
    }
}

#[test]
fn find_scans_past_inspection_and_separates_result_limits_from_incomplete_scans() {
    let mut f = Fixture {
        last: 300,
        ..Fixture::default()
    };
    let query: Selector = serde_json::from_value(json!({"name":"Late cell"})).unwrap();
    let result = Tree::inspect(&f, &0, Some(&query)).unwrap();
    assert!(!result.truncated);
    assert_eq!(result.elements.len(), 1);
    let reference = result.elements[0].element.as_deref().unwrap();
    assert_eq!(
        Tree::read(&f, &0, None, Some(reference))
            .unwrap()
            .target()
            .unwrap(),
        250
    );
    let many: Selector = serde_json::from_value(json!({"toggle":"Off"})).unwrap();
    let result = Tree::inspect(&f, &0, Some(&many)).unwrap();
    assert!(result.results_limited && !result.scan_incomplete);
    assert_eq!(result.elements.len(), 20);
    f.last = 1200;
    let result = Tree::inspect(&f, &0, Some(&query)).unwrap();
    assert!(result.scan_incomplete && !result.results_limited);
    assert!(result.elements[0].element.is_none());
}

#[test]
fn virtualized_misses_never_confirm_absence_or_disable_visible_references() {
    let mut f = Fixture {
        virtualized: true,
        ..Fixture::default()
    };
    let query: Selector = serde_json::from_value(json!({"name":"Late cell"})).unwrap();
    let missed = Tree::inspect(&f, &0, Some(&query)).unwrap();
    assert!(missed.elements.is_empty() && !missed.results_limited);
    assert!(
        !missed.scan_incomplete,
        "the provider walk itself completed"
    );
    assert_eq!(
        serde_json::to_value(missed).unwrap()["virtualizationPossible"],
        true
    );
    assert!(
        Tree::read(&f, &0, Some(&query), None)
            .unwrap()
            .condition(&query, true)
            .is_err()
    );
    assert!(
        !Tree::read(&f, &0, Some(&query), None)
            .unwrap()
            .condition(&query, false)
            .unwrap()
            .0
    );
    f.last = 250;
    let found = Tree::inspect(&f, &0, Some(&query)).unwrap();
    assert!(!found.truncated);
    let id = found.elements[0].element.as_deref().unwrap();
    assert_eq!(
        Tree::read(&f, &0, None, Some(id))
            .unwrap()
            .target()
            .unwrap(),
        250
    );
    f.virtualized = false;
    f.last = 0;
    let empty = Tree::inspect(&f, &0, Some(&query)).unwrap();
    assert!(!empty.truncated);
    assert!(
        serde_json::to_value(empty)
            .unwrap()
            .get("virtualizationPossible")
            .is_none()
    );
}

#[test]
fn never_read_password_or_unknown_subtrees_and_check_liveness() {
    let mut f = Fixture {
        last: 8,
        deep: true,
        password: Some(1),
        ..Fixture::default()
    };
    let tree = Tree::read(&f, &0, None, None).unwrap();
    assert_eq!(tree.elements.len(), 1);
    assert!(!tree.truncated);
    f.unknown = true;
    let s = selector();
    let tree = Tree::read(&f, &0, Some(&s), None).unwrap();
    assert!(tree.condition(&s, true).is_err());
    assert_eq!(f.reads.get(), 1);
    f.stopped = true;
    assert!(Tree::read(&f, &0, None, None).is_err());
}

#[test]
fn incomplete_or_ambiguous_trees_do_not_authorize_actions_or_confirm_absence() {
    let id = "uia:dab153bd381e4f6945f7aa90";
    let s = selector();
    let mut f = Fixture {
        last: 1,
        ..Fixture::default()
    };
    assert_eq!(
        Tree::read(&f, &0, None, Some(id))
            .unwrap()
            .target()
            .unwrap(),
        1
    );
    assert!(
        Tree::read(&f, &0, Some(&s), None)
            .unwrap()
            .condition(&s, false)
            .unwrap()
            .0
    );
    f.last = 2;
    assert!(
        Tree::read(&f, &0, Some(&s), None)
            .unwrap()
            .condition(&s, false)
            .is_err()
    );
    f.last = 3;
    assert!(Tree::read(&f, &0, None, Some(id)).is_err());
    for (deep, last, cap) in [(true, 16, 16), (false, 200, 200)] {
        let f = Fixture {
            deep,
            last,
            ..Fixture::default()
        };
        let tree = Tree::read(&f, &0, None, None).unwrap();
        assert_eq!(tree.visited, cap);
        assert!(tree.truncated);
        assert!(
            tree.elements
                .iter()
                .all(|v| v.element.is_none() && v.operations.is_empty())
        );
        assert!(tree.condition(&s, true).is_err());
        let f = Fixture {
            last: last - 1,
            ..f
        };
        assert!(!Tree::read(&f, &0, None, None).unwrap().truncated);
    }
}
