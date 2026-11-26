use super::*;

#[test]
fn url_encoding_of_spaces_and_dot_paths() {
    assert_eq!(url_encode("Workspace.Simulator"), "Workspace.Simulator");
    assert_eq!(url_encode("two words"), "two%20words");
    assert_eq!(url_encode("a&b=c"), "a%26b%3Dc");
}

#[test]
fn missing_port_file_does_not_crash() {
    // Only checks that it does not panic; it may return Some/None depending on the environment.
    let _ = from_port_file();
}

#[test]
fn find_node_by_name_and_short_uuid() {
    let node_list = vec![
        TreeRow {
            id: "aabbccdd-1111-2222-3333-444455556666".into(),
            item_name: "Box".into(),
            class_str: "Part".into(),
            parent_ref: None,
        },
    ];
    assert!(find_node(&node_list, "Box").is_some());
    assert!(find_node(&node_list, "box").is_some());
    assert!(find_node(&node_list, "aabbccdd").is_some());
    assert!(find_node(&node_list, "missing").is_none());
}

#[test]
fn verify_names_what_studio_and_the_model_disagree_on() {
    let row = |id: &str, name: &str| TreeRow { id: id.into(), item_name: name.into(), class_str: "Part".into(), parent_ref: None };
    let (a, b) = (row("a", "Kept"), row("b", "Ghost"));
    let model: std::collections::HashMap<String, &TreeRow> = [("a".to_string(), &a), ("b".to_string(), &b)].into();
    let same: std::collections::HashSet<String> = ["a".to_string(), "b".to_string()].into();
    assert!(census_report(&same, &model).is_none());
    let studio: std::collections::HashSet<String> = ["a".to_string(), "c".to_string(), "d".to_string()].into();
    let report = census_report(&studio, &model).unwrap();
    assert!(report.contains("2 object(s) in Studio are missing"));
    assert!(report.contains("1 object(s) in the model are gone from Studio: Ghost"));
}

mod header_tests {
    use super::super::*;

    #[test]
    fn headers_are_lowercased() {
        let raw = "HTTP/1.1 200 OK\r\nContent-Type: text/xml\r\nX-Syncix-Skipped-Enums: 3";
        let h = parse_headers(raw);
        assert_eq!(h.get("content-type").unwrap(), "text/xml");
        assert_eq!(h.get("x-syncix-skipped-enums").unwrap(), "3");
    }

    /// The status line is not a header; if it got into the map by mistake
    /// a meaningless key like "http/1.1 200 ok" would appear.
    #[test]
    fn status_line_is_not_a_header() {
        let h = parse_headers("HTTP/1.1 404 Not Found\r\nX-A: 1");
        assert_eq!(h.len(), 1);
        assert!(h.contains_key("x-a"));
    }

    #[test]
    fn colon_in_value_is_kept() {
        let h = parse_headers("HTTP/1.1 200 OK\r\nLocation: https://a.b/c:1");
        assert_eq!(h.get("location").unwrap(), "https://a.b/c:1");
    }

    #[test]
    fn no_headers_gives_empty_map() {
        assert!(parse_headers("HTTP/1.1 200 OK").is_empty());
        assert!(parse_headers("").is_empty());
    }
}
