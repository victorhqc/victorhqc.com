use std::process::Output;

pub fn assert_homepage_refusal(output: &Output) {
    assert!(!output.status.success(), "{output:?}");
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "Error: The homepage would have no landscape photos.\nConfirm with --allow-empty-homepage.\n",
        "expected only the error and flag guidance, not an interactive prompt"
    );
}
