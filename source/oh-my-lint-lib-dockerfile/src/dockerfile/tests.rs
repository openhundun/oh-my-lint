use std::borrow::Cow;
use std::path::Path;

use oh_my_lint_lib_core::engine::LocatedFinding;
use oh_my_lint_lib_core::error::Error;
use oh_my_lint_lib_core::model::Severity;
use oh_my_lint_lib_core::span::Span;

use super::{Analysis, analyze, fix, rule_families};

const PATH: &str = "Dockerfile";

fn check_invariants(source: &str, analysis: &Analysis) {
    let mut previous = 0;
    for located in &analysis.findings {
        assert_eq!(located.block_span, Span::new(0, source.len()));
        assert_eq!(located.finding.severity, Severity::Warning);
        assert!(located.finding.fix.is_none());
        assert!(!located.fixable);
        assert!(located.finding.span.start >= previous);
        assert!(located.finding.span.start <= located.finding.span.end);
        assert!(located.finding.span.end <= source.len());
        assert!(source.is_char_boundary(located.finding.span.start));
        assert!(source.is_char_boundary(located.finding.span.end));
        previous = located.finding.span.start;
        match located.finding.code.as_deref() {
            Some("dockerfile-instruction-layout") | Some("dockerfile-quoted-assignment") | Some("dockerfile-run-layout") => {
                assert_eq!(located.finding.rule, "dockerfile-layout")
            }
            Some("dockerfile-image-qualified") | Some("dockerfile-image-tag") => assert_eq!(located.finding.rule, "dockerfile-images"),
            other => panic!("unexpected finding code: {other:?}"),
        }
    }
}

fn analysis(source: &str) -> Analysis {
    let analysis = analyze(Path::new(PATH), source).expect("analyze Dockerfile");
    check_invariants(source, &analysis);
    analysis
}

fn findings_for(source: &str, code: &str) -> Vec<LocatedFinding> {
    analysis(source).findings.into_iter().filter(|located| located.finding.code.as_deref() == Some(code)).collect()
}

fn assert_clean(source: &str) {
    let findings = analysis(source).findings;
    assert!(
        findings.is_empty(),
        "{source:?}: {:?}",
        findings.iter().map(|located| (located.finding.code.clone(), located.finding.span)).collect::<Vec<_>>()
    );
}

fn assert_single(source: &str, code: &str, expected_slice: &str) {
    let findings = analysis(source).findings;
    assert_eq!(findings.len(), 1, "{source:?}: {:?}", findings.iter().map(|located| located.finding.code.clone()).collect::<Vec<_>>());
    assert_eq!(findings[0].finding.code.as_deref(), Some(code));
    let span = findings[0].finding.span;
    assert_eq!(&source[span.start..span.end], expected_slice);
}

#[test]
fn instruction_layout_reports_exact_keyword_indent_and_as_spans() {
    let source = "  from docker.io/library/ubuntu:24.04 As base\n";
    let findings = analysis(source).findings;
    assert_eq!(findings.len(), 3);
    let spans: Vec<(usize, usize, &str)> = findings
        .iter()
        .map(|located| {
            let span = located.finding.span;
            (span.start, span.end, &source[span.start..span.end])
        })
        .collect();
    let as_start = source.find("As").expect("AS keyword");
    assert_eq!(spans, vec![(0, 2, "  "), (2, 6, "from"), (as_start, as_start + 2, "As")]);
    assert!(
        findings
            .iter()
            .all(|located| located.finding.rule == "dockerfile-layout" && located.finding.code.as_deref() == Some("dockerfile-instruction-layout"))
    );
    let tabbed = "\tFROM docker.io/library/ubuntu:24.04\n";
    assert_single(tabbed, "dockerfile-instruction-layout", "\t");
    let mixed = "FrOM docker.io/library/ubuntu:24.04\n";
    assert_single(mixed, "dockerfile-instruction-layout", "FrOM");
    let lower_as = "FROM docker.io/library/ubuntu:24.04 as base\n";
    assert_single(lower_as, "dockerfile-instruction-layout", "as");
}

#[test]
fn instruction_layout_leaves_onbuild_and_heredoc_bodies_unchanged() {
    let source = "FROM docker.io/library/ubuntu:24.04 AS base\nRUN echo hi\nENV A=\"1\"\nARG TARGETARCH\nONBUILD run echo hi\nRUN <<EOF\nfrom lower as inner\nENV KEY value\nEOF\n";
    assert_clean(source);
}

#[test]
fn quoted_assignments_accept_valid_forms() {
    let source = "ARG TARGETARCH\nARG EMPTY=\"\"\nARG VERSION=\"1.0\"\nENV EMPTY=\"\"\nENV NAME=\"value\"\nENV EXPANDED=\"${NAME}:${VERSION}\"\n";
    assert_clean(source);
}

#[test]
fn quoted_assignments_reject_invalid_forms_with_pair_spans() {
    let cases = [
        ("ARG X=\n", "X="),
        ("ENV X=\n", "X="),
        ("ARG X=value\n", "X=value"),
        ("ARG X='value'\n", "X='value'"),
        ("ENV X=value\n", "X=value"),
        ("ENV X='value'\n", "X='value'"),
        ("ENV KEY value\n", "KEY value"),
        ("ENV KEY \"value\"\n", "KEY \"value\""),
        ("ARG X=\"value\"tail\n", "X=\"value\"tail"),
        ("ENV X=\"value\"tail\n", "X=\"value\"tail"),
        ("ARG A=\"1\" B=\"2\"\n", "ARG A=\"1\" B=\"2\""),
        ("ENV A=\"1\" B=\"2\"\n", "ENV A=\"1\" B=\"2\""),
    ];
    for (source, expected) in cases {
        assert_single(source, "dockerfile-quoted-assignment", expected);
    }
}

#[test]
fn run_layout_reports_invalid_multiline_headers_with_first_line_spans() {
    let first = "RUN apt-get update && \\\n    apt-get install -y curl\n";
    let first_findings = findings_for(first, "dockerfile-run-layout");
    assert_eq!(first_findings.len(), 1);
    let first_span = first_findings[0].finding.span;
    assert_eq!(first_span, Span::new(0, "RUN apt-get update && \\".len()));
    assert_eq!(&first[first_span.start..first_span.end], "RUN apt-get update && \\");
    let cases = [
        ("RUN apt-get update && \\\n    apt-get install -y curl\n", "RUN apt-get update && \\"),
        ("RUN --mount=type=secret,id=x cmd && \\\n    next\n", "RUN --mount=type=secret,id=x cmd && \\"),
        ("RUN apt-get update && \\\r\n    apt-get install -y curl\r\n", "RUN apt-get update && \\"),
    ];
    for (source, expected) in cases {
        assert_single(source, "dockerfile-run-layout", expected);
    }
    let crlf = "RUN apt-get update && \\\r\n    apt-get install -y curl\r\n";
    let crlf_findings = findings_for(crlf, "dockerfile-run-layout");
    assert_eq!(crlf_findings.len(), 1);
    let crlf_span = crlf_findings[0].finding.span;
    assert_eq!(crlf_span, Span::new(0, crlf.find("\r\n").expect("CRLF line break")));
    assert!(!crlf[crlf_span.start..crlf_span.end].contains('\r'));
}

#[test]
fn run_layout_accepts_clean_multiline_single_line_json_and_heredoc_forms() {
    let clean = [
        "RUN \\\n    cmd1 && \\\n    cmd2\n",
        "RUN --mount=type=secret,id=x \\\n    cmd1 && \\\n    cmd2\n",
        "RUN --mount=type=cache,target=/tmp \\\n    make\n",
        "RUN echo hi\n",
        "RUN [\"echo\", \"hi\"]\n",
        "RUN tee /etc/x > /dev/null <<EOF\nfrom lower\nRUN echo hi\nEOF\n",
        "RUN --mount=type=secret,id=x \\\n    tee /etc/x > /dev/null <<EOF\nbody\nEOF\n",
        "RUN tee /etc/x > /dev/null <<EOF\nfrom lower \\\nRUN echo hi\nEOF\n",
        "RUN \\\n    tee /etc/x <<EOF\nRUN echo hi && \\\n    RUN apt-get update\nEOF\n",
    ];
    for source in clean {
        assert_clean(source);
    }
    let lowercase = "run \\\n    cmd1 && \\\n    cmd2\n";
    assert!(findings_for(lowercase, "dockerfile-run-layout").is_empty());
    assert_eq!(findings_for(lowercase, "dockerfile-instruction-layout").len(), 1);
}

#[test]
fn image_references_accept_qualified_tagged_local_and_internal_forms() {
    let clean = [
        "FROM docker.io/library/ubuntu:24.04\n",
        "FROM docker.io/library/ubuntu:24.04@sha256:abc\n",
        "FROM ghcr.io/example/image:1\n",
        "FROM localhost/example:1\n",
        "FROM localhost:5000/example:1\n",
        "FROM scratch\n",
        "FROM ${IMAGE_REGISTRY}/${IMAGE_REPOSITORY_PREFIX}/tool:1\n",
        "FROM docker.io/library/alpine:3.20 AS Base\nFROM bAsE\n",
        "FROM docker.io/library/alpine:3.20 AS Base\nCOPY --from=base /a /b\n",
        "FROM docker.io/library/alpine:3.20 AS Base\nCOPY --from=BASE /a /b\n",
        "FROM docker.io/library/alpine:3.20 AS Base\nCOPY --from=\"docker.io/library/ubuntu:24.04\" /a /b\n",
        "FROM docker.io/library/alpine:3.20 AS Base\nCOPY --from=\"${IMAGE_REGISTRY}/${IMAGE_REPOSITORY_PREFIX}/tool:1\" /a /b\n",
        "FROM scratch\nCOPY --from=scratch /a /b\n",
        "COPY --from=docker.io/library/ubuntu:24.04@sha256:abc /a /b\n",
        "COPY --from=localhost:5000/example:1 /a /b\n",
    ];
    for source in clean {
        assert_clean(source);
    }
}

#[test]
fn image_qualified_rejects_missing_or_incomplete_registries() {
    let from_cases = [
        ("FROM ubuntu:24.04\n", "ubuntu"),
        ("FROM library/ubuntu:24.04\n", "library/ubuntu"),
        ("FROM docker.io/ubuntu:24.04\n", "docker.io/ubuntu"),
        ("FROM ${REGISTRY}/ubuntu:24.04\n", "${REGISTRY}/ubuntu"),
        ("FROM ${IMAGE_REGISTRY}/ubuntu:24.04\n", "${IMAGE_REGISTRY}/ubuntu"),
        ("FROM ${IMAGE_REGISTRY}/${IMAGE_REPOSITORY_PREFIX}/:24.04\n", "${IMAGE_REGISTRY}/${IMAGE_REPOSITORY_PREFIX}/"),
        ("FROM scratch:24.04\n", "scratch"),
        ("FROM docker.io/library/ubuntu:24.04 AS base\nFROM base:24.04\n", "base"),
        ("FROM base:24.04\nFROM docker.io/library/ubuntu:24.04 AS base\n", "base"),
    ];
    for (source, expected) in from_cases {
        assert_single(source, "dockerfile-image-qualified", expected);
    }
    let copy_cases = [
        ("COPY --from=ubuntu:24.04 /a /b\n", "--from=ubuntu:24.04"),
        ("COPY --from=\"ubuntu:24.04\" /a /b\n", "--from=\"ubuntu:24.04\""),
        ("COPY --from=docker.io/ubuntu:24.04 /a /b\n", "--from=docker.io/ubuntu:24.04"),
        ("COPY --from=${REGISTRY}/ubuntu:24.04 /a /b\n", "--from=${REGISTRY}/ubuntu:24.04"),
        (
            "COPY --from=${IMAGE_REGISTRY}/${IMAGE_REPOSITORY_PREFIX}/:24.04 /a /b\n",
            "--from=${IMAGE_REGISTRY}/${IMAGE_REPOSITORY_PREFIX}/:24.04",
        ),
        ("COPY --from=\"${IMAGE_REGISTRY}/ubuntu:24.04\" /a /b\n", "--from=\"${IMAGE_REGISTRY}/ubuntu:24.04\""),
        ("COPY --from=base:24.04 /a /b\nFROM docker.io/library/ubuntu:24.04 AS base\n", "--from=base:24.04"),
    ];
    for (source, expected) in copy_cases {
        assert_single(source, "dockerfile-image-qualified", expected);
    }
}

#[test]
fn image_tag_requires_explicit_tags_and_keeps_digest_separate() {
    let from_cases = [
        ("FROM docker.io/library/ubuntu\n", "docker.io/library/ubuntu"),
        ("FROM docker.io/library/ubuntu@sha256:abc\n", "docker.io/library/ubuntu@sha256:abc"),
        ("FROM ${IMAGE_REGISTRY}/${IMAGE_REPOSITORY_PREFIX}/tool\n", "${IMAGE_REGISTRY}/${IMAGE_REPOSITORY_PREFIX}/tool"),
    ];
    for (source, expected) in from_cases {
        assert_single(source, "dockerfile-image-tag", expected);
    }
    let copy_cases = [
        ("COPY --from=docker.io/library/ubuntu /a /b\n", "--from=docker.io/library/ubuntu"),
        ("COPY --from=docker.io/library/ubuntu@sha256:abc /a /b\n", "--from=docker.io/library/ubuntu@sha256:abc"),
        (
            "COPY --from=${IMAGE_REGISTRY}/${IMAGE_REPOSITORY_PREFIX}/tool /a /b\n",
            "--from=${IMAGE_REGISTRY}/${IMAGE_REPOSITORY_PREFIX}/tool",
        ),
        ("COPY --from=localhost:5000/example /a /b\n", "--from=localhost:5000/example"),
        ("COPY --from=\"docker.io/library/ubuntu\" /a /b\n", "--from=\"docker.io/library/ubuntu\""),
    ];
    for (source, expected) in copy_cases {
        assert_single(source, "dockerfile-image-tag", expected);
    }
    let with_digest = "FROM docker.io/library/ubuntu:24.04 AS base\nFROM base@sha256:abc\n";
    let tag_findings = findings_for(with_digest, "dockerfile-image-tag");
    assert_eq!(tag_findings.len(), 1);
    let tag_span = tag_findings[0].finding.span;
    assert_eq!(&with_digest[tag_span.start..tag_span.end], "base@sha256:abc");
    let qualified_findings = findings_for(with_digest, "dockerfile-image-qualified");
    assert_eq!(qualified_findings.len(), 1);
    let qualified_span = qualified_findings[0].finding.span;
    assert_eq!(&with_digest[qualified_span.start..qualified_span.end], "base");
}

#[test]
fn parse_failures_return_unsupported_with_path() {
    let sources = ["ARG X=\"unterminated\n", "RUN <<EOF\nbody\n"];
    for source in sources {
        let error = analyze(Path::new("fixtures/bad.Dockerfile"), source).expect_err("parse failure");
        match error {
            Error::Unsupported(message) => {
                assert!(message.contains("could not parse Dockerfile"), "{message}");
                assert!(message.contains("fixtures/bad.Dockerfile"), "{message}");
            }
            other => panic!("unexpected error: {other}"),
        }
        let error = fix(Path::new("fixtures/bad.Dockerfile"), source).expect_err("fix parse failure");
        match error {
            Error::Unsupported(message) => {
                assert!(message.contains("could not parse Dockerfile"), "{message}");
                assert!(message.contains("fixtures/bad.Dockerfile"), "{message}");
            }
            other => panic!("unexpected error: {other}"),
        }
    }
}

#[test]
fn rule_families_expose_two_families_and_five_codes() {
    let families = rule_families();
    assert_eq!(families.len(), 2);
    assert_eq!(families[0].id, "dockerfile-layout");
    assert_eq!(families[0].description, "Dockerfile instruction and assignment layout rules");
    assert_eq!(families[1].id, "dockerfile-images");
    assert_eq!(families[1].description, "Dockerfile image reference rules");
    let layout_codes: Vec<&str> = families[0].codes.iter().map(|doc| doc.code).collect();
    assert_eq!(layout_codes, vec!["dockerfile-instruction-layout", "dockerfile-quoted-assignment", "dockerfile-run-layout"]);
    assert!(families[0].codes[2].before.contains('\n'));
    assert!(families[0].codes[2].after.contains('\n'));
    let image_codes: Vec<&str> = families[1].codes.iter().map(|doc| doc.code).collect();
    assert_eq!(image_codes, vec!["dockerfile-image-qualified", "dockerfile-image-tag"]);
    for family in families {
        for doc in family.codes {
            assert!(!doc.code.is_empty());
            assert!(!doc.description.is_empty());
            assert!(!doc.applies_to.is_empty());
            assert!(!doc.when.is_empty());
            assert!(!doc.layout.is_empty());
            assert!(!doc.rationale.is_empty());
            assert!(!doc.before.is_empty());
            assert!(!doc.after.is_empty());
        }
    }
}

#[test]
fn fix_preserves_original_and_remaining_findings() {
    let source = "  from ubuntu\nARG X=value\nRUN apt-get update && \\\n    apt-get install -y curl\n";
    let analyzed = analysis(source);
    assert!(!analyzed.findings.is_empty());
    let fixed = fix(Path::new(PATH), source).expect("fix Dockerfile");
    assert!(matches!(&fixed.text, Cow::Borrowed(_)));
    assert_eq!(fixed.text.as_ref(), source);
    assert!(fixed.applied.is_empty());
    assert!(fixed.applied_codes.is_empty());
    assert_eq!(fixed.remaining.len(), analyzed.findings.len());
    for (remaining, expected) in fixed.remaining.iter().zip(&analyzed.findings) {
        assert_eq!(remaining.block_span, expected.block_span);
        assert_eq!(remaining.fixable, expected.fixable);
        assert_eq!(remaining.finding, expected.finding);
    }
    assert_eq!(
        fixed.remaining.iter().map(|located| located.finding.code.clone()).collect::<Vec<_>>(),
        analyzed.findings.iter().map(|located| located.finding.code.clone()).collect::<Vec<_>>()
    );
    for code in [
        "dockerfile-instruction-layout",
        "dockerfile-quoted-assignment",
        "dockerfile-run-layout",
        "dockerfile-image-qualified",
        "dockerfile-image-tag",
    ] {
        assert!(fixed.remaining.iter().any(|located| located.finding.code.as_deref() == Some(code)), "{code}");
    }
}
