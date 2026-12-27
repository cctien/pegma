//! Read public metadata without invoking the CLI, Git, or network providers.
use pegma::Catalogue;

#[test]
fn search_preserves_catalogue_order_and_matches_each_field() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(
        root.path().join("catalogue.yaml"),
        r#"
papers:
  zulu: {title: Graphs, methods: [GRIT], venue: ICML}
  alpha: {title: Graph Theory}
"#,
    )
    .unwrap();
    let catalogue = Catalogue::open(root.path()).unwrap();
    assert_eq!(catalogue.papers().len(), 2);
    for query in ["ZULU", "graphs", "grit", "icml"] {
        assert_eq!(
            catalogue
                .search(query)
                .map(|p| p.id.as_str())
                .collect::<Vec<_>>(),
            ["zulu"]
        );
    }
    assert_eq!(
        catalogue
            .search("graph")
            .map(|p| p.id.as_str())
            .collect::<Vec<_>>(),
        ["zulu", "alpha"]
    );
    assert!(catalogue.search("unknown").next().is_none());
}

#[test]
fn invalid_metadata_is_reported() {
    for yaml in [
        "{}",
        "papers: []",
        "papers: {a: {}}",
        "papers: {1: {title: A}}",
        "papers: [",
    ] {
        assert!(Catalogue::parse(yaml).is_err(), "{yaml}");
    }
}
