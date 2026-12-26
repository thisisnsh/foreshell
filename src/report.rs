//! Open a draft in the browser. No history, logs or settings go into the link.
use std::env::consts::{ARCH, OS};
use std::process::{Command, Stdio};
use url::Url;

pub fn issue_url(title: Option<&str>) -> Url {
    let mut url = Url::parse(concat!(env!("CARGO_PKG_REPOSITORY"), "/issues/new")).unwrap();
    url.query_pairs_mut()
        .append_pair("template", "bug.yml")
        .append_pair("release", env!("CARGO_PKG_VERSION"))
        .append_pair("platform", &format!("{OS} {ARCH}"));
    if let Some(title) = title.map(str::trim).filter(|s| !s.is_empty()) {
        url.query_pairs_mut().append_pair("title", title);
    }
    url
}

pub fn open(url: &Url) -> bool {
    let opener = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    Command::new(opener)
        .arg(url.as_str())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draft_only_prefills_the_public_build_details() {
        let url = issue_url(None);
        assert_eq!(
            url.as_str().split('?').next().unwrap(),
            "https://github.com/thisisnsh/foreshell/issues/new"
        );
        let fields: Vec<_> = url.query_pairs().into_owned().collect();
        assert_eq!(
            fields,
            [
                ("template".into(), "bug.yml".into()),
                ("release".into(), env!("CARGO_PKG_VERSION").into()),
                ("platform".into(), format!("{OS} {ARCH}")),
            ]
        );
        let form = include_str!("../.github/ISSUE_TEMPLATE/bug.yml");
        for (id, _) in &fields[1..] {
            assert!(form.lines().any(|line| line.trim() == format!("id: {id}")));
        }
    }

    #[test]
    fn title_cannot_change_other_query_fields() {
        let title = "Tab + #2 &template=other? ⇥";
        let url = issue_url(Some(title));
        assert_eq!(url.query_pairs().count(), 4);
        assert_eq!(
            url.query_pairs().last().unwrap(),
            ("title".into(), title.into())
        );
    }
}
