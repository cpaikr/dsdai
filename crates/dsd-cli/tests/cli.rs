//! The CLI as an external process, against the synthetic fixture.
#![allow(clippy::many_single_char_names, clippy::format_collect)]

mod support;

use serde_json::{Value, json};
use support::{Work, contents_of, dsd, replace_once};

fn s(p: &std::path::Path) -> String {
    p.display().to_string()
}

fn text_rows(result: &Value) -> Vec<(String, String)> {
    result["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| (r["path"].as_str().unwrap().to_owned(), r["text"].as_str().unwrap_or("").to_owned()))
        .collect()
}

// ---------------------------------------------------------------------------
// process contract

#[test]
fn public_fixture_matches_its_sources() {
    let committed = std::fs::read(support::repo().join("fixtures/public/sample.dsd")).unwrap();
    let built = support::fixture_bytes();
    if std::env::var_os("DSD_UPDATE_FIXTURES").is_some() {
        std::fs::write(support::repo().join("fixtures/public/sample.dsd"), &built).unwrap();
        return;
    }
    assert!(committed == built, "fixtures/public/sample.dsd is stale; rerun with DSD_UPDATE_FIXTURES=1");
}

#[test]
fn bare_invocation_prints_root_help() {
    let bare = dsd::<_, &str>([]);
    let help = dsd(["--help"]);
    assert_eq!((bare.code, help.code), (0, 0));
    assert_eq!(bare.stdout, help.stdout);
    assert!(bare.stdout.starts_with("Read, check, and surgically edit"));
    assert!(bare.stdout.contains("set-cell"));
    assert!(bare.stderr.is_empty());
}

#[test]
fn version_is_plain_text_and_json() {
    let v = dsd(["--version"]);
    assert_eq!(v.stdout, format!("dsd {}\n", env!("CARGO_PKG_VERSION")));
    let r = dsd(["version"]).ok();
    assert_eq!(r["version"], env!("CARGO_PKG_VERSION"));
    assert!(r["target"].is_string() || r["target"].is_null());
    assert!(r.get("releaseCheck").is_none(), "plain version stays local");
}

/// Runs `dsd` with release checks enabled but unable to refresh: a relative
/// cache directory is refused, and incidental checks never refresh without a
/// cache, so no request is made. Fixture-origin builds get an unreachable origin.
fn dsd_with_release_checks(args: &[&str]) -> support::Run {
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_dsd"))
        .args(args)
        .env_remove("DSD_NO_UPDATE_CHECK")
        .env("DSD_CACHE_DIR", "relative-cache")
        .env("DSD_FIXTURE_RELEASE_ORIGIN", "http://127.0.0.1:9")
        .output()
        .unwrap();
    support::Run {
        code: out.status.code().unwrap_or(-1),
        stdout: String::from_utf8(out.stdout).unwrap(),
        stderr: String::from_utf8(out.stderr).unwrap(),
    }
}

#[test]
fn version_check_respects_the_opt_out_and_reports_in_one_envelope() {
    let run = dsd(["version", "--check"]);
    assert!(run.stderr.is_empty());
    assert_eq!(run.stdout.matches('\n').count(), 1);
    let v = run.json();
    assert_eq!(v["command"], "version");
    assert!(v.get("advisories").is_none());
    let check = &run.ok()["releaseCheck"];
    assert_eq!(check["freshness"], "unavailable");
    assert_eq!(check["currentVersion"], env!("CARGO_PKG_VERSION"));
    assert!(check["problems"][0].as_str().unwrap().contains("DSD_NO_UPDATE_CHECK"), "{check}");
    assert_eq!(run.json()["result"]["nextStep"], Value::Null);
}

#[test]
fn upgrade_check_refuses_an_unmanaged_build_without_network() {
    for run in [dsd(["upgrade", "--check"]), dsd_with_release_checks(&["upgrade", "--check"])] {
        let e = run.fails("unmanaged_installation");
        assert!(e["hint"].as_str().unwrap().contains("README"));
        assert_eq!(run.json()["command"], "upgrade");
        assert!(run.json().get("advisories").is_none());
        assert_eq!(run.stdout.matches('\n').count(), 1);
        assert!(run.stderr.is_empty(), "stages go only to a terminal");
    }
}

#[test]
fn advisories_never_change_results_or_exit_status() {
    let w = Work::new("advisories");
    let src = s(&w.src());
    let quiet = dsd(["check", &src, "--no-schema"]);
    let noted = dsd_with_release_checks(&["check", &src, "--no-schema"]);
    assert_eq!(noted.code, 0);
    let mut v = noted.json();
    let advisories = v.as_object_mut().unwrap().remove("advisories").expect("an evidence advisory");
    assert_eq!(advisories.as_array().unwrap().len(), 1);
    assert_eq!(advisories[0]["code"], "update_check_unavailable");
    assert!(advisories[0]["message"].as_str().unwrap().contains("DSD_CACHE_DIR"));
    assert_eq!(v, quiet.json(), "only advisories differ");
    assert!(noted.stderr.is_empty());

    // Text views keep stdout and put the notice on stderr.
    let text = ["outline", src.as_str(), "--format", "text"];
    let (quiet, noted) = (dsd(text), dsd_with_release_checks(&text));
    assert_eq!((noted.code, noted.stdout.as_str()), (0, quiet.stdout.as_str()));
    assert_eq!(noted.stderr.lines().count(), 1);
    assert!(noted.stderr.starts_with("dsd notice: "), "{}", noted.stderr);

    // Failures and invalid invocations carry no advisory and keep their status.
    let missing = dsd_with_release_checks(&["inspect", &s(&w.path("nope.dsd"))]);
    missing.fails("file_not_found");
    assert!(missing.json().get("advisories").is_none() && missing.stderr.is_empty());
    let invalid = dsd_with_release_checks(&["outline", "--format", "text"]);
    invalid.fails("invalid_invocation");
    assert!(invalid.json().get("advisories").is_none() && invalid.stderr.is_empty());
    let version = dsd_with_release_checks(&["version"]);
    assert!(version.ok().get("releaseCheck").is_none() && version.json().get("advisories").is_none());
}

#[test]
fn invalid_invocations_exit_2_with_one_json_document() {
    for args in [vec!["nope"], vec!["set-cell"], vec!["find", "x.dsd", "a", "--limit", "0"]] {
        let run = dsd(&args);
        let e = run.fails("invalid_invocation");
        assert!(e["hint"].as_str().unwrap().contains("--help"), "{args:?}");
        assert_eq!(run.stdout.matches('\n').count(), 1, "one newline-terminated document");
        assert!(run.stderr.is_empty());
    }
}

#[test]
fn success_envelope_shape() {
    let w = Work::new("envelope");
    let run = dsd(["check", &s(&w.src()), "--no-schema"]);
    assert!(run.stdout.ends_with('\n') && run.stdout.matches('\n').count() == 1);
    assert!(run.stderr.is_empty());
    let v = run.json();
    assert_eq!(v["ok"], true);
    assert_eq!(v["command"], "check");
    assert_eq!(v["error"], Value::Null);
    assert_eq!(v["metadata"]["contract"], "1");
    assert!(v["warnings"].is_array());
    let pretty = dsd(["check", &s(&w.src()), "--no-schema", "--pretty"]);
    assert!(pretty.stdout.lines().count() > 3);
    assert_eq!(serde_json::from_str::<Value>(&pretty.stdout).unwrap(), v);
}

#[test]
fn missing_file_is_a_failure_envelope() {
    let w = Work::new("missing");
    dsd(["inspect", &s(&w.path("nope.dsd"))]).fails("file_not_found");
}

// ---------------------------------------------------------------------------
// reading

#[test]
fn check_and_inspect_are_clean() {
    let w = Work::new("clean");
    let r = dsd(["check", &s(&w.src()), "--no-schema"]).ok();
    assert_eq!(r["passed"], true);
    assert_eq!(r["issues"], json!([]));
    let r = dsd(["inspect", &s(&w.src())]).ok();
    let image = &r["members"][2];
    assert_eq!(image["name"], support::IMAGE_NAME);
    assert_eq!(image["nameEncoding"], "cp949");
    assert_eq!(image["utf8Flag"], false);
    assert_eq!(r["document"]["lineEndings"], "CRLF");
    assert_eq!(r["document"]["counts"]["TABLE"], 4);
}

#[test]
fn text_view() {
    let w = Work::new("view");
    let run = dsd(["read", &s(&w.src()), "--format", "text"]);
    assert_eq!(run.code, 0);
    let out = &run.stdout;
    assert!(out.contains("# schema: \"dart4.xsd\"\n"));
    assert!(!out.contains("# unverified"));
    assert!(out.contains("\nL25     COVER/COVER-TITLE"), "{out}");
    assert!(out.contains("\"감   사   보   고   서\"\n"), "spacing kept exactly");
    assert!(!out.contains("홍길동"), "cell text lives in `table`");
    assert!(!out.contains("◆click◆"), "scaffolding hidden by default");

    let r = dsd(["read", &s(&w.src())]).ok();
    let rows = text_rows(&r);
    for row in [
        ("SECTION-1/P", "우리는 가나다테크 주식회사(이하 \"회사\")의 재무제표를 감사하였습니다.\n둘째 줄입니다."),
        ("COVER/P", "\n\n"),
        ("SECTION-2/TITLE", "재무상태표"),
        ("SECTION-2/IMAGE/IMG", "대표이사 확인서.jpg"),
        ("COVER/PGBRK", ""),
        ("DOCUMENT-HEADER/SUMMARY/EXTRACTION[ACODE=FIN_STAT]", "100"),
    ] {
        assert!(rows.contains(&(row.0.to_owned(), row.1.to_owned())), "{row:?}");
    }
    let stub = r["rows"].as_array().unwrap().iter().find(|r| r["table"]["index"] == 4).unwrap();
    assert_eq!(stub["path"], "SECTION-2/TABLE");
    assert_eq!((stub["table"]["rows"].as_u64(), stub["table"]["cols"].as_u64()), (Some(4), Some(3)));
    let line = r["rows"].as_array().unwrap().iter().find(|r| r["path"] == "SECTION-2/TITLE").unwrap()["line"]
        .as_u64()
        .unwrap();
    let xml = w.contents();
    assert!(
        xml.split("\r\n").nth(usize::try_from(line).unwrap() - 1).unwrap().contains("<TITLE ATOC=\"Y\" ATOCID=\"4\">")
    );

    let rows = text_rows(&dsd(["read", &s(&w.src()), "--scaffold"]).ok());
    assert!(rows.contains(&("INSERTION/COMMENT".into(), "◆click◆ 예시: 정정 안내 문단 삽입".into())));
    assert!(rows.contains(&("INSERTION/LIBRARY/FILENAME".into(), "01_예시 감사인 보고서".into())));
    let run = dsd(["read", &s(&w.src()), "--scaffold", "--no-header", "--format", "text"]);
    assert!(run.stdout.starts_with("L7 "));

    let txt = w.path("sample.txt");
    let r = dsd(["read", &s(&w.src()), "-o", &s(&txt), "--format", "text"]).ok();
    assert_eq!(r["format"], "text");
    assert!(std::fs::read_to_string(&txt).unwrap().contains("# legend:"));
    let mut names: Vec<String> =
        std::fs::read_dir(&w.dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    assert_eq!(names, ["sample.dsd", "sample.txt"], "no image assets");
    let run = dsd(["read", &s(&w.src()), "-o", &s(&txt)]);
    run.fails("output_exists");
}

#[test]
fn text_view_shows_elements_it_has_no_rule_for() {
    let w = Work::new("unknown");
    let mut xml = w.contents();
    for (old, new) in [
        ("<P>1. 일반사항</P>", "<NEWTHING AFLAG=\"Y\" ANOTE=\"a b\"><P>1. 일반사항</P>설명</NEWTHING>"),
        ("<P USERMARK=\"B\">감사의견</P>", "<P USERMARK=\"B\">감사<EMPHASIS AKIND=\"1\">의견</EMPHASIS></P>"),
        ("<WARNING>", "<CAUTION>주의 문구</CAUTION><WARNING>"),
        ("ATOCID=\"4\">재무상태표</TITLE>", "ATOCID=\"4\">재무상태표</TITLE>떠도는 글"),
        (">Ⅰ.유동자산</TD>", "><EMPHASIS>Ⅰ.유동자산</EMPHASIS></TD>"),
    ] {
        xml = replace_once(&xml, old, new);
    }
    let v = w.variant("unknown.dsd", &xml);
    let r = dsd(["read", &s(&v)]).ok();
    let rows = text_rows(&r);
    let note = "SECTION-2/NEWTHING[AFLAG=Y ANOTE=\"a b\"]";
    let at = rows.iter().position(|r| r == &(note.to_owned(), String::new())).unwrap();
    assert_eq!(rows[at + 1], (format!("{note}/P"), "1. 일반사항".into()));
    assert_eq!(rows[at + 2], (format!("{note}/#text"), "설명".into()));
    assert!(rows.contains(&("SECTION-1/P".into(), "감사⟦EMPHASIS[AKIND=1]⟧의견⟦/EMPHASIS⟧".into())));
    assert!(rows.contains(&("SECTION-1/CAUTION".into(), "주의 문구".into())));
    assert!(rows.contains(&("SECTION-2/#text".into(), "떠도는 글".into())));
    let stub = r["rows"].as_array().unwrap().iter().find(|r| r["table"]["index"] == 3).unwrap();
    assert_eq!(stub["table"]["unverified"], json!(["EMPHASIS"]));
    assert_eq!(r["unverified"], json!(["CAUTION", "EMPHASIS", "NEWTHING"]));
    let text = dsd(["read", &s(&v), "--format", "text"]).stdout;
    assert!(text.contains("# unverified: [\"CAUTION\", \"EMPHASIS\", \"NEWTHING\"]"));
    assert!(text.contains("T3 rows=6 cols=3 -> table 3 [contains unverified EMPHASIS]"));
}

#[test]
fn text_view_edge_layouts() {
    let w = Work::new("edges");
    let mut xml = w.contents();
    for (old, new) in [
        ("ATOCID=\"4\">재무상태표</TITLE>\r\n", "ATOCID=\"4\">재무상태표</TITLE>\r\n\r\n떠도는 글\r\n"),
        ("ATOCID=\"3\">(첨부)재 무 제 표</TITLE>", "ATOCID=\"3\">(첨부)재 무 제 표</TITLE>\u{3000}\u{3000}"),
        (
            "<P>1. 일반사항</P>",
            "<P>1. 일반사항<TABLE><TBODY><TR><TD>셀</TD></TR></TBODY></TABLE>끝</P><NEWTHING>앞<COMMENT>안내</COMMENT>뒤</NEWTHING>",
        ),
    ] {
        xml = replace_once(&xml, old, new);
    }
    let v = w.variant("edges.dsd", &xml);
    let r = dsd(["read", &s(&v)]).ok();
    let stray = r["rows"].as_array().unwrap().iter().find(|r| r["text"] == "떠도는 글").unwrap();
    let line = usize::try_from(stray["line"].as_u64().unwrap()).unwrap();
    assert_eq!(xml.split("\r\n").nth(line - 1).unwrap(), "떠도는 글");
    let rows = text_rows(&r);
    assert!(rows.contains(&("SECTION-1/#text".into(), "\u{3000}\u{3000}".into())));
    assert!(rows.contains(&("SECTION-1/TITLE".into(), "(첨부)재 무 제 표".into())));
    assert!(rows.contains(&("SECTION-2/P".into(), "1. 일반사항⟦T4 -> table 4⟧끝".into())));
    assert!(rows.contains(&("SECTION-2/NEWTHING".into(), "앞뒤".into())));
}

#[test]
fn find_is_whitespace_insensitive() {
    let w = Work::new("find");
    let r = dsd(["find", &s(&w.src()), "자산총계"]).ok();
    assert!(r["matches"].as_array().unwrap().iter().any(|m| m["locator"] == "T3R6C1"));
    let r = dsd(["find", &s(&w.src()), "자산총계", "--exact"]).ok();
    assert_eq!(r["matches"], json!([]));
    assert_eq!(dsd(["find", &s(&w.src()), "자산총계", "--exact", "--format", "text"]).stdout, "no matches\n");
    dsd(["find", &s(&w.src()), "  "]).fails("invalid_argument");
    assert_eq!(dsd(["find", &s(&w.src()), "- 1"]).ok()["query"], "- 1", "text may start with '-'");
}

#[test]
fn span_edges_keep_line_breaks_and_spaces() {
    // A `&cr;` alone in a SPAN and a space at a SPAN's end belong to the line:
    // trimming each SPAN on its own used to join "기타" and "이어진 줄".
    let w = Work::new("span-edges");
    let spans = " <SPAN>&amp;cr;</SPAN><SPAN>이어진 </SPAN><SPAN>줄</SPAN>";
    let span_xml = replace_once(&w.contents(), "<P>1. 일반사항</P>", &format!("<P>1. 일반사항{spans}</P>"));
    let span_xml = replace_once(&span_xml, ">기타</TD>", &format!(">기타{spans}</TD>"));
    let v = w.variant("span.dsd", &span_xml);
    let (p, cell) = ("1. 일반사항\n이어진 줄", "기타\n이어진 줄");

    let r = dsd(["table", &s(&v), "4"]).ok();
    assert_eq!(r["tables"][0]["rows"][3]["cells"][0]["text"], cell);

    let r = dsd(["find", &s(&v), "이어진 줄"]).ok();
    let found: Vec<(&str, &str)> = r["matches"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| (m["locator"].as_str().unwrap(), m["text"].as_str().unwrap()))
        .collect();
    assert_eq!(found, [("L149", p), ("T4R4C1", cell)]);

    assert_eq!(
        diff_lines(&w.src(), &v),
        [
            "~ L149 -> L149  \"1. 일반사항\" -> \"1. 일반사항\\n이어진 줄\"",
            "~ T4R4C1 -> T4R4C1  \"기타\" -> \"기타\\n이어진 줄\""
        ]
    );
    // The same text written without SPANs reads the same.
    let plain_xml = replace_once(&w.contents(), "<P>1. 일반사항</P>", "<P>1. 일반사항&amp;cr;이어진 줄</P>");
    let plain = w.variant("plain.dsd", &replace_once(&plain_xml, ">기타</TD>", ">기타&amp;cr;이어진 줄</TD>"));
    assert_eq!(diff_lines(&plain, &v), Vec::<String>::new());

    let r = dsd(["compare", &s(&w.src()), &s(&v)]).ok();
    let items = r["items"].as_array().unwrap();
    let text = items.iter().find(|i| i["kind"] == "text").unwrap();
    assert_eq!(text["text"]["other"], p);
    let t4 = items.iter().find(|i| i["base"]["table"] == 4).unwrap();
    assert_eq!(t4["cells"][0]["otherText"], cell);
}

#[test]
fn table_coordinates_follow_spans() {
    let w = Work::new("table");
    let out = dsd(["table", &s(&w.src()), "4", "--format", "text"]).stdout;
    assert!(out.contains("C1 ^ covered by R1C1"));
    assert!(out.contains("C2 TE \"60,000\" ACODE=SH5_NM"));
    let r = dsd(["table", &s(&w.src()), "4"]).ok();
    let t = &r["tables"][0];
    assert_eq!(t["rows"][0]["cells"][0]["rowspan"], 2);
    assert_eq!(t["rows"][1]["cells"][0]["coveredBy"], "R1C1");
    dsd(["table", &s(&w.src()), "9"]).fails("invalid_argument");
}

#[test]
fn outline_lists_structure() {
    let w = Work::new("outline");
    let r = dsd(["outline", &s(&w.src())]).ok();
    let entries = r["entries"].as_array().unwrap();
    assert!(entries.iter().any(|e| e["kind"] == "table" && e["index"] == 3 && e["rows"] == 6));
    assert!(entries.iter().any(|e| e["kind"] == "section" && e["title"] == "재무상태표" && e["depth"] == 1));
    let text = dsd(["outline", &s(&w.src()), "--format", "text"]).stdout;
    assert!(text.contains("  SECTION-2 재무상태표\n"));
}

// ---------------------------------------------------------------------------
// editing

fn set_cell(src: &std::path::Path, out: &std::path::Path, t: &str, r: &str, c: &str, text: &str) -> support::Run {
    dsd(["set-cell", &s(src), "-o", &s(out), "--table", t, "--row", r, "--col", c, "--text", text])
}

#[test]
fn set_cell_preserves_everything_else() {
    let w = Work::new("setcell");
    let out = w.path("out.dsd");
    let r = set_cell(&w.src(), &out, "3", "4", "2", "1,100,000").ok();
    assert_eq!(r["changes"][0]["op"], "set-cell");
    assert_eq!(r["sha256"].as_str().unwrap().len(), 64);
    assert_eq!(contents_of(&out), w.contents().replacen(">1,000,000</TD>", ">1,100,000</TD>", 1));
    let (a, b) = (dsd::read_archive(&w.src()).unwrap(), dsd::read_archive(&out).unwrap());
    for (x, y) in a.members.iter().zip(&b.members) {
        assert_eq!((&x.raw_name, x.flags, x.dos_time, x.dos_date), (&y.raw_name, y.flags, y.dos_time, y.dos_date));
    }
    assert_eq!(a.members[2].payload, b.members[2].payload, "untouched members keep their compressed bytes");
}

#[test]
fn set_cell_keeps_paragraph_wrapper_and_escapes() {
    let w = Work::new("escape");
    let out = w.path("out.dsd");
    set_cell(&w.src(), &out, "2", "1", "1", "A & \"B\"\n<C>").ok();
    assert!(contents_of(&out).contains("<P>A &amp; &quot;B&quot;&amp;cr;&lt;C&gt;</P>"));
}

#[test]
fn set_cell_refuses_mixed_content_unless_flattened() {
    let w = Work::new("mixed");
    let out = w.path("out.dsd");
    let run = set_cell(&w.src(), &out, "2", "1", "2", "x");
    run.fails("edit_refused");
    assert!(run.error_text().contains("--flatten"));
    assert!(!out.exists());
    dsd([
        "set-cell",
        &s(&w.src()),
        "-o",
        &s(&out),
        "--table",
        "2",
        "--row",
        "1",
        "--col",
        "2",
        "--text",
        "x",
        "--flatten",
    ])
    .ok();
}

#[test]
fn tu_cell_requires_unit_value() {
    let w = Work::new("tu");
    let base = |out: &std::path::Path| {
        vec![
            "set-cell".to_owned(),
            s(&w.src()),
            "-o".into(),
            s(out),
            "--table".into(),
            "1".into(),
            "--row".into(),
            "2".into(),
            "--col".into(),
            "1".into(),
            "--text".into(),
            "2026년 12월 31일".into(),
        ]
    };
    let run = dsd(base(&w.path("o.dsd")));
    run.fails("edit_refused");
    assert!(run.error_text().contains("AUNITVALUE=\"20251231\""), "{}", run.stdout);
    let mut args = base(&w.path("a.dsd"));
    args.extend(["--unit-value".into(), "20261230".into()]);
    let run = dsd(&args);
    run.fails("edit_refused");
    assert!(run.error_text().contains("text shows date 20261231 but AUNITVALUE is 20261230"));
    assert!(!w.path("a.dsd").exists());
    let mut args = base(&w.path("b.dsd"));
    args.extend(["--unit-value".into(), "20261231".into()]);
    dsd(&args).ok();
    assert!(contents_of(&w.path("b.dsd")).contains("AUNITVALUE=\"20261231\""));
    let diff = dsd(["diff", &s(&w.src()), &s(&w.path("b.dsd")), "--format", "text"]).stdout;
    assert!(diff.contains("@AUNITVALUE \"20251231\" -> \"20261231\""), "{diff}");
    let r = dsd(["diff", &s(&w.src()), &s(&w.path("b.dsd"))]).ok();
    assert_eq!(r["changes"][0]["attributes"][0], json!({"name": "AUNITVALUE", "old": "20251231", "new": "20261231"}));
}

#[test]
fn set_cell_refuses_span_covered_coordinates() {
    let w = Work::new("span");
    let run = set_cell(&w.src(), &w.path("o.dsd"), "4", "1", "3", "X");
    run.fails("edit_refused");
    assert!(run.error_text().contains("covered by the spanning cell at R1C2"));
    set_cell(&w.src(), &w.path("o.dsd"), "4", "1", "2", "X").ok();
}

#[test]
fn check_warns_when_period_copies_disagree() {
    let w = Work::new("period");
    let repeat = "<TU ALIGN=\"RIGHT\" AUNIT=\"PERIODTO2\" AUNITVALUE=\"20251231\" HEIGHT=\"23\" WIDTH=\"333\">2025년 12월 31일</TU>";
    let xml = w.contents().replacen("<TD HEIGHT=\"23\" WIDTH=\"249\">까지</TD>", repeat, 1);
    let v = w.variant("v.dsd", &xml);
    let r = dsd(["check", &s(&v), "--no-schema"]).ok();
    assert!(!r.to_string().contains("period-mismatch"));
    let run = dsd([
        "set-cell",
        &s(&v),
        "-o",
        &s(&w.path("o.dsd")),
        "--table",
        "1",
        "--row",
        "2",
        "--col",
        "1",
        "--text",
        "2026년 12월 31일",
        "--unit-value",
        "20261231",
    ]);
    run.ok();
    assert!(run.json()["warnings"].to_string().contains("period-mismatch"));
    let r = dsd(["check", &s(&w.path("o.dsd")), "--no-schema"]).ok();
    assert!(r.to_string().contains("PERIODTO/PERIODTO2 TU cells disagree: T1R2C1=20261231, T1R2C2=20251231"));
}

#[test]
fn currency_unit_value_is_a_code() {
    let w = Work::new("won");
    let unit = "<TU ALIGN=\"RIGHT\" AUNIT=\"WON\" AUNITVALUE=\"1\" HEIGHT=\"23\" WIDTH=\"249\">(단위 : 원)</TU>";
    let xml = w.contents().replacen("<TD HEIGHT=\"23\" WIDTH=\"249\">까지</TD>", unit, 1);
    let v = w.variant("v.dsd", &xml);
    assert!(!dsd(["check", &s(&v), "--no-schema"]).ok().to_string().contains("unit-value"));
    let run_with = |text: &str, value: &str, out: &str| {
        dsd([
            "set-cell",
            &s(&v),
            "-o",
            &s(&w.path(out)),
            "--table",
            "1",
            "--row",
            "2",
            "--col",
            "2",
            "--text",
            text,
            "--unit-value",
            value,
        ])
    };
    let run = run_with("(단위 : 천원)", "1000", "a.dsd");
    run.fails("edit_refused");
    assert!(run.error_text().contains("AUNIT=WON takes a code (1=원, 2=천원, 3=백만원), not \"1000\""));
    let run = run_with("(단위 : 천원)", "3", "b.dsd");
    assert!(run.error_text().contains("text shows 천원 (code 2) but AUNITVALUE is 3 (백만원)"));
    run_with("(단위 : 천원)", "2", "c.dsd").ok();
    assert!(contents_of(&w.path("c.dsd")).contains("AUNITVALUE=\"2\""));
    run_with("직원 (단위 : 천원)", "2", "d.dsd").ok();
    let stale = w.variant("stale.dsd", &xml.replace("(단위 : 원)", "(단위 : 백만원)"));
    let r = dsd(["check", &s(&stale), "--no-schema"]).ok();
    assert!(r.to_string().contains("T1R2C2: TU WON: text shows 백만원 (code 3) but AUNITVALUE is 1 (원)"));
}

#[test]
fn set_cell_fills_empty_and_self_closing_wrappers() {
    let w = Work::new("wrappers");
    let a = w.path("a.dsd");
    dsd(["copy-row", &s(&w.src()), "--table", "4", "--row", "3", "--clear", "-o", &s(&a)]).ok();
    set_cell(&a, &w.path("b.dsd"), "4", "4", "1", "김철수").ok();
    assert!(contents_of(&w.path("b.dsd")).contains("WIDTH=\"191\">김철수</TD>"));
    let bad = w.variant("bad.dsd", &w.contents().replace("<P>가나다테크 주식회사</P>", "<P USERMARK=\"B\"/>"));
    set_cell(&bad, &w.path("c.dsd"), "2", "1", "1", "NEW").ok();
    assert!(contents_of(&w.path("c.dsd")).contains("<P USERMARK=\"B\">NEW</P>"));
}

#[test]
fn negative_text_value_is_accepted() {
    let w = Work::new("negative");
    set_cell(&w.src(), &w.path("o.dsd"), "3", "4", "3", "-700,000").ok();
    assert!(contents_of(&w.path("o.dsd")).contains(">-700,000</TD>"));
}

#[test]
fn replace_guards_count_and_skips_markup() {
    let w = Work::new("replace");
    let o = s(&w.path("o.dsd"));
    let run = dsd(["replace", &s(&w.src()), "--old", "1,500,000", "--new", "1,600,000", "-o", &o]);
    run.fails("count_mismatch");
    assert!(run.error_text().contains("found 2 occurrence(s)"));
    dsd(["replace", &s(&w.src()), "--old", "1,500,000", "--new", "1,600,000", "--expect", "2", "-o", &o]).ok();
    dsd(["replace", &s(&w.src()), "--old", "NORMAL", "--new", "X", "-o", &s(&w.path("b.dsd"))]).fails("text_not_found");
    dsd(["replace", &s(&w.src()), "--old", "x", "--new", "y"]).fails("invalid_invocation");
}

#[test]
fn replace_ignores_entities_scaffolding_and_comments() {
    let w = Work::new("replace2");
    let o = s(&w.path("o.dsd"));
    dsd(["replace", &s(&w.src()), "--old", "&", "--new", "와", "--expect", "any", "-o", &o]).fails("text_not_found");
    let r = dsd(["replace", &s(&w.src()), "--old", "감사인", "--new", "X", "--dry-run"]).ok();
    assert_eq!(r["count"], 1);
    let v = w.variant("c.dsd", &w.contents().replace("<P>1. 일반사항</P>", "<P>1. 일반<!-- a > b 사항 -->사항</P>"));
    assert_eq!(dsd(["replace", &s(&v), "--old", "사항", "--new", "X", "--dry-run"]).ok()["count"], 1);
    dsd([
        "replace",
        &s(&w.src()),
        "--old",
        "하였습니다.\n둘째",
        "--new",
        "하였습니다. 둘째",
        "-o",
        &s(&w.path("b.dsd")),
    ])
    .ok();
    assert!(contents_of(&w.path("b.dsd")).contains("하였습니다. 둘째 줄입니다."));
}

#[test]
fn preexisting_errors_do_not_block_unrelated_edits() {
    let w = Work::new("preexisting");
    let v = w.variant("v.dsd", &w.contents().replace("COLSPAN=\"2\" HEIGHT=\"23\"", "COLSPAN=\"3\" HEIGHT=\"23\""));
    dsd(["copy-row", &s(&v), "--table", "3", "--row", "4", "-o", &s(&w.path("o.dsd"))]).ok();
}

#[test]
fn clear_empties_mixed_cells_and_unit_values() {
    let w = Work::new("clear");
    let r = dsd(["copy-row", &s(&w.src()), "--table", "2", "--row", "1", "--clear", "-o", &s(&w.path("o.dsd"))]).ok();
    assert!(r["changes"][0]["summary"].as_str().unwrap().contains("structure kept"));
    assert!(contents_of(&w.path("o.dsd")).contains("<P></P>\r\n<P></P>"));
}

#[test]
fn apply_validates_field_types() {
    let w = Work::new("apply-types");
    let edits = w.path("edits.json");
    for (bad, needle) in [
        (json!({"op": "set-cell", "table": 3, "row": 4, "col": 2, "text": null}), "missing field \"text\""),
        (json!({"op": "copy-row", "table": 3, "row": 4, "clear": "false"}), "true or false"),
        (json!({"op": "delete-row", "table": 3, "row": null}), "missing field \"row\""),
        (json!({"op": "set-cell", "table": 3, "row": 4, "col": 2, "txt": "1"}), "unknown field"),
        (json!({"op": "replace", "old": "a", "new": "b", "expect": "abc"}), "positive integer"),
        (json!({"op": "teleport"}), "unknown op"),
    ] {
        std::fs::write(&edits, json!([bad]).to_string()).unwrap();
        let run = dsd(["apply", &s(&w.src()), &s(&edits), "-o", &s(&w.path("o.dsd"))]);
        run.fails("invalid_argument");
        assert!(run.error_text().contains(needle), "{needle}: {}", run.stdout);
        assert!(run.error_text().starts_with("edit #1"));
    }
    std::fs::write(&edits, "{}").unwrap();
    dsd(["apply", &s(&w.src()), &s(&edits), "-o", &s(&w.path("o.dsd"))]).fails("invalid_argument");
}

#[test]
fn copy_then_delete_row_restores_bytes() {
    let w = Work::new("copydelete");
    let (a, b) = (w.path("a.dsd"), w.path("b.dsd"));
    dsd(["copy-row", &s(&w.src()), "--table", "3", "--row", "4", "--clear", "-o", &s(&a)]).ok();
    assert!(contents_of(&a).contains("<TD HEIGHT=\"23\" VALIGN=\"MIDDLE\" WIDTH=\"247\"></TD>"));
    dsd(["delete-row", &s(&a), "--table", "3", "--row", "5", "-o", &s(&b)]).ok();
    assert_eq!(contents_of(&b), w.contents());
}

#[test]
fn row_locks_are_respected() {
    let w = Work::new("locks");
    let o = s(&w.path("o.dsd"));
    let run = dsd(["delete-row", &s(&w.src()), "--table", "3", "--row", "6", "-o", &o]);
    run.fails("edit_refused");
    assert!(run.error_text().contains("ADELETE=\"N\""));
    dsd(["delete-row", &s(&w.src()), "--table", "3", "--row", "6", "--force-locked", "-o", &o]).ok();
}

/// `check --against` passes and reports no new warning-level issue.
fn checks_clean(out: &std::path::Path, original: &std::path::Path) {
    let r = dsd(["check", &s(out), "--against", &s(original), "--no-schema"]).ok();
    let warned: Vec<&Value> = r["issues"].as_array().unwrap().iter().filter(|i| i["level"] == "warning").collect();
    assert!(warned.is_empty(), "{warned:?}");
}

#[test]
fn copied_rows_join_the_spans_they_sit_in() {
    let w = Work::new("rowspan-copy");
    let (a, b) = (w.path("a.dsd"), w.path("b.dsd"));
    // R2 sits under the header's 주주명 ROWSPAN: the copy extends it.
    let r = dsd(["copy-row", &s(&w.src()), "--table", "4", "--row", "2", "-o", &s(&a)]).ok();
    assert!(r["changes"][0]["notes"][0].as_str().unwrap().contains("R1C1 ROWSPAN 2 -> 3"));
    let xml = contents_of(&a);
    assert!(xml.contains("HEIGHT=\"83\" ROWSPAN=\"3\" VALIGN=\"MIDDLE\" WIDTH=\"191\">주주명</TH>"), "{xml}");
    let t = &dsd(["table", &s(&a), "4"]).ok()["tables"][0];
    assert_eq!((t["rowCount"].as_u64(), t["rows"][2]["cells"][0]["coveredBy"].as_str()), (Some(5), Some("R1C1")));
    checks_clean(&a, &w.src());
    dsd(["delete-row", &s(&a), "--table", "4", "--row", "3", "-o", &s(&b)]).ok();
    assert_eq!(contents_of(&b), w.contents(), "deleting the copy shrinks the span back");

    // Copying the row that anchors the span leaves the spanning cell out of the copy.
    let c = w.path("c.dsd");
    dsd(["copy-row", &s(&w.src()), "--table", "4", "--row", "1", "-o", &s(&c)]).ok();
    let t = &dsd(["table", &s(&c), "4"]).ok()["tables"][0];
    assert_eq!(t["rows"][1]["cells"][0]["coveredBy"], "R1C1");
    assert_eq!(t["rows"][1]["cells"][1]["text"], "당기말");
    checks_clean(&c, &w.src());
}

#[test]
fn deleting_a_span_anchor_row_moves_the_cell_down() {
    let w = Work::new("rowspan-delete");
    let a = w.path("a.dsd");
    let r = dsd(["delete-row", &s(&w.src()), "--table", "4", "--row", "1", "-o", &s(&a)]).ok();
    assert!(r["changes"][0]["notes"][0].as_str().unwrap().contains("R1C1 moved to R2"));
    let t = &dsd(["table", &s(&a), "4"]).ok()["tables"][0];
    let first: Vec<&str> =
        t["rows"][0]["cells"].as_array().unwrap().iter().map(|c| c["text"].as_str().unwrap()).collect();
    assert_eq!(first, ["주주명", "주식수(주)", "지분율(%)"]);
    assert!(t["rows"][0]["cells"][0].get("rowspan").is_none());
    assert!(contents_of(&a).contains("HEIGHT=\"23\" VALIGN=\"MIDDLE\" WIDTH=\"191\">주주명</TH>"));
    checks_clean(&a, &w.src());
}

#[test]
fn columns_copy_and_delete_with_widths_and_spans() {
    let w = Work::new("cols");
    let (a, b) = (w.path("a.dsd"), w.path("b.dsd"));
    // The table keeps its 626 width: COLs rescale in proportion, largest
    // remainder first, and cell WIDTHs follow (sum(COL) - 9).
    let r = dsd(["copy-col", &s(&w.src()), "--table", "3", "--col", "2", "--clear", "-o", &s(&a)]).ok();
    assert!(r["changes"][0]["notes"].to_string().contains("rescaled to keep the table's WIDTH"));
    let t = &dsd(["table", &s(&a), "3"]).ok()["tables"][0];
    assert_eq!(t["colWidths"], json!([197, 143, 143, 143]));
    assert_eq!(
        (t["rows"][2]["cells"][1]["text"].as_str(), t["rows"][2]["cells"][2]["text"].as_str()),
        (Some("1,500,000"), Some(""))
    );
    let text = contents_of(&a);
    assert!(text.contains("<TABLE ACLASS=\"NORMAL\" AFIXTABLE=\"N\" BORDER=\"1\" WIDTH=\"626\">"));
    assert!(text.contains("HEIGHT=\"23\" WIDTH=\"188\">과      목</TH>"));
    assert!(text.contains("HEIGHT=\"23\" VALIGN=\"MIDDLE\" WIDTH=\"134\">1,500,000</TD>"));
    checks_clean(&a, &w.src());
    dsd(["delete-col", &s(&a), "--table", "3", "--col", "3", "-o", &s(&b)]).ok();
    assert_eq!(dsd(["table", &s(&b), "3"]).ok()["tables"][0]["colWidths"], json!([197, 143, 143]));
    checks_clean(&b, &w.src());

    // A COLSPAN crossing the column widens, keeping WIDTH = sum(COL) - 9
    // inside the unchanged 600 table width.
    let c = w.path("c.dsd");
    let r = dsd(["copy-col", &s(&w.src()), "--table", "4", "--col", "2", "-o", &s(&c)]).ok();
    assert!(r["changes"][0]["notes"][0].as_str().unwrap().contains("COLSPAN 2 -> 3"));
    let text = contents_of(&c);
    assert!(text.contains("COLSPAN=\"3\" HEIGHT=\"23\" VALIGN=\"MIDDLE\" WIDTH=\"441\">당기말</TH>"));
    assert!(text.contains("ROWSPAN=\"2\" VALIGN=\"MIDDLE\" WIDTH=\"141\">주주명</TH>"));
    assert_eq!(dsd(["table", &s(&c), "4"]).ok()["tables"][0]["colWidths"], json!([150, 150, 150, 150]));
    checks_clean(&c, &w.src());

    // A Dart3-era table (cell WIDTH = sum(COL) + 9 x COLSPAN, TABLE WIDTH =
    // sum(COL) + 9 per column) keeps its TABLE WIDTH too: the COLs give up
    // the 9 the new column costs.
    let legacy_text = {
        let text = w.contents();
        let start = text.find("<TABLE ACLASS=\"NORMAL\" AFIXTABLE=\"N\" BORDER=\"1\" WIDTH=\"626\">").unwrap();
        let end = start + text[start..].find("</TABLE>").unwrap();
        let t3 = text[start..end]
            .replace("WIDTH=\"626\"", "WIDTH=\"653\"")
            .replace("WIDTH=\"247\"", "WIDTH=\"265\"")
            .replace("WIDTH=\"176\"", "WIDTH=\"194\"");
        format!("{}{t3}{}", &text[..start], &text[end..])
    };
    let legacy = w.variant("legacy.dsd", &legacy_text);
    let l = w.path("l.dsd");
    let r = dsd(["copy-col", &s(&legacy), "--table", "3", "--col", "2", "-o", &s(&l)]).ok();
    assert!(r["changes"][0]["notes"].to_string().contains("Dart3-era"));
    assert_eq!(dsd(["table", &s(&l), "3"]).ok()["tables"][0]["colWidths"], json!([195, 141, 141, 140]));
    let text = contents_of(&l);
    assert!(text.contains("BORDER=\"1\" WIDTH=\"653\">"));
    assert!(text.contains("HEIGHT=\"23\" WIDTH=\"204\">과      목</TH>"));
    assert!(text.contains("HEIGHT=\"23\" VALIGN=\"MIDDLE\" WIDTH=\"149\">1,200,000</TD>"));
    checks_clean(&l, &legacy);
    // More columns than the width has units cannot keep it.
    let run =
        dsd(["copy-col", &s(&w.src()), "--table", "4", "--col", "2", "--count", "600", "-o", &s(&w.path("n.dsd"))]);
    run.fails("edit_refused");
    assert!(run.error_text().contains("too narrow"));
    let d = w.path("d.dsd");
    dsd(["delete-col", &s(&w.src()), "--table", "4", "--col", "3", "-o", &s(&d)]).ok();
    assert!(contents_of(&d).contains("HEIGHT=\"23\" VALIGN=\"MIDDLE\" WIDTH=\"191\">당기말</TH>"));
    checks_clean(&d, &w.src());

    let locked = w.variant(
        "locked.dsd",
        &replace_once(
            &w.contents(),
            "ADELETECOL=\"Y\" AMOVECOL=\"N\" HEIGHT=\"23\" WIDTH=\"176\">제 5 기",
            "ADELETECOL=\"N\" AMOVECOL=\"N\" HEIGHT=\"23\" WIDTH=\"176\">제 5 기",
        ),
    );
    let run = dsd(["delete-col", &s(&locked), "--table", "3", "--col", "2", "-o", &s(&w.path("e.dsd"))]);
    run.fails("edit_refused");
    assert!(run.error_text().contains("ADELETECOL"));
    dsd(["delete-col", &s(&locked), "--table", "3", "--col", "2", "--force-locked", "-o", &s(&w.path("e.dsd"))]).ok();
    dsd(["delete-col", &s(&w.src()), "--table", "2", "--col", "9", "-o", &s(&w.path("f.dsd"))])
        .fails("invalid_argument");
}

#[test]
fn tables_and_paragraphs_copy_insert_and_delete() {
    let w = Work::new("blocks");
    let (a, b) = (w.path("a.dsd"), w.path("b.dsd"));
    let r = dsd(["copy-table", &s(&w.src()), "--table", "3", "--clear", "-o", &s(&a)]).ok();
    assert!(r["changes"][0]["summary"].as_str().unwrap().contains("as T4..T4"));
    assert_eq!(dsd(["inspect", &s(&a)]).ok()["document"]["counts"]["TABLE"], 5);
    assert_eq!(dsd(["table", &s(&a), "4"]).ok()["tables"][0]["rows"][2]["cells"][1]["text"], "");
    dsd(["delete-table", &s(&a), "--table", "4", "-o", &s(&b)]).ok();
    assert_eq!(contents_of(&b), w.contents());
    let run = dsd(["copy-table", &s(&w.src()), "--table", "1", "-o", &s(&w.path("c.dsd"))]);
    run.fails("edit_refused");
    assert!(run.error_text().contains("TABLE-GROUP"));

    let (c, d) = (w.path("p.dsd"), w.path("q.dsd"));
    dsd(["insert-paragraph", &s(&w.src()), "--after-table", "3", "--text", "2. 새 주석\n둘째 줄", "-o", &s(&c)]).ok();
    assert!(contents_of(&c).contains("</TABLE>\r\n\r\n<P>2. 새 주석&amp;cr;둘째 줄</P>\r\n\r\n<P>1. 일반사항</P>"));
    let line = dsd(["find", &s(&c), "새 주석"]).ok()["matches"][0]["line"].as_u64().unwrap().to_string();
    dsd(["delete-paragraph", &s(&c), "--line", &line, "-o", &s(&d)]).ok();
    assert_eq!(contents_of(&d), w.contents());
    let e = w.path("e.dsd");
    dsd(["insert-paragraph", &s(&w.src()), "--before-table", "4", "--text", "앞", "-o", &s(&e)]).ok();
    assert!(contents_of(&e).contains("<P>1. 일반사항</P>\r\n\r\n<P>앞</P>\r\n\r\n<TABLE"));
    let run =
        dsd(["insert-paragraph", &s(&w.src()), "--after-table", "3", "--after-line", "1", "--text", "x", "-o", &s(&e)]);
    run.fails("invalid_invocation");
    dsd(["insert-paragraph", &s(&w.src()), "--text", "x", "-o", &s(&e)]).fails("invalid_invocation");
    let f = w.path("f.dsd");
    // An anchor inside the form's TABLE-GROUP places the paragraph beside the group.
    let r = dsd(["insert-paragraph", &s(&w.src()), "--after-table", "1", "--text", "뒤", "-o", &s(&f)]).ok();
    assert!(r["changes"][0]["notes"][0].as_str().unwrap().contains("TABLE-GROUP"));
    let xml = contents_of(&f);
    let (group_end, p) = (xml.find("</TABLE-GROUP>").unwrap() + "</TABLE-GROUP>".len(), xml.find("<P>뒤</P>").unwrap());
    assert!(p >= group_end && xml[group_end..p].trim().is_empty(), "the paragraph follows the group");
    dsd(["copy-row", &s(&w.src()), "--table", "4", "--row", "3", "--count", "1001", "-o", &s(&w.path("g.dsd"))])
        .fails("invalid_argument");
    dsd(["delete-paragraph", &s(&w.src()), "--line", "1", "-o", &s(&e)]).fails("invalid_argument");
}

#[test]
fn structural_edits_refuse_out_of_range_sizes() {
    let w = Work::new("huge-size");
    let v = w.variant(
        "v.dsd",
        &replace_once(
            &w.contents(),
            "<TD HEIGHT=\"23\" VALIGN=\"MIDDLE\" WIDTH=\"191\">홍길동",
            "<TD HEIGHT=\"23\" VALIGN=\"MIDDLE\" WIDTH=\"9223372036854775807\">홍길동",
        ),
    );
    let (src, o) = (s(&v), s(&w.path("o.dsd")));
    for args in [
        vec!["copy-row", &src, "--table", "4", "--row", "3", "--count", "1000", "-o", &o],
        vec!["copy-col", &src, "--table", "4", "--col", "2", "-o", &o],
        vec!["delete-row", &src, "--table", "4", "--row", "3", "-o", &o],
    ] {
        let e = dsd(&args).fails("invalid_argument");
        assert!(e["message"].as_str().unwrap().contains("beyond"), "{e}");
    }
}

#[test]
fn hostile_sizes_in_another_table_never_crash_an_edit() {
    let w = Work::new("huge-heights");
    // T4's header rows carry a ROWSPAN cell; make their heights overflow when summed.
    let xml = w.contents();
    let head = xml.rfind("<THEAD>").unwrap();
    let (before, after) = xml.split_at(head);
    let huge = "<TR ACOPY=\"Y\" ADELETE=\"Y\" HEIGHT=\"9223372036854775807\">";
    let after = after.replacen("<TR ACOPY=\"Y\" ADELETE=\"Y\" HEIGHT=\"30\">", huge, 2);
    let v = w.variant("v.dsd", &[before, &after].concat());
    let o = w.path("o.dsd");
    set_cell(&v, &o, "3", "3", "2", "1,600,000").ok();
    dsd(["check", &s(&o)]).ok();
}

#[test]
fn structural_edits_handle_nested_tables() {
    let w = Work::new("nested");
    let nested = "<TD HEIGHT=\"23\" VALIGN=\"MIDDLE\" WIDTH=\"191\">기타
<TABLE BORDER=\"1\" WIDTH=\"100\">
<COLGROUP WIDTH=\"100\">
<COL WIDTH=\"100\"></COL>
</COLGROUP>
<TBODY>
<TR HEIGHT=\"30\">
<TD HEIGHT=\"23\" WIDTH=\"91\">내부</TD>
</TR>
</TBODY>
</TABLE>
</TD>";
    let v = w.variant(
        "v.dsd",
        &replace_once(&w.contents(), "<TD HEIGHT=\"23\" VALIGN=\"MIDDLE\" WIDTH=\"191\">기타</TD>", nested),
    );
    let (a, b) = (w.path("a.dsd"), w.path("b.dsd"));
    dsd(["copy-row", &s(&v), "--table", "4", "--row", "4", "--clear", "-o", &s(&a)]).ok();
    let xml = contents_of(&a);
    assert_eq!(xml.matches("내부").count(), 1, "the copy's nested text is cleared");
    assert_eq!(xml.matches("기타").count(), 1, "the copy's own text is cleared");
    let r = dsd(["delete-table", &s(&v), "--table", "4", "-o", &s(&b)]).ok();
    assert!(r["changes"][0]["notes"][0].as_str().unwrap().contains("renumbered by -2"));
}

#[test]
fn replace_leaves_protected_phrases_alone() {
    let w = Work::new("except");
    let v =
        w.variant("v.dsd", &replace_once(&w.contents(), "<P>1. 일반사항</P>", "<P>당반기 분ㆍ반기 검토 반기말</P>"));
    let r = dsd(["replace", &s(&v), "--old", "반기", "--new", "분기", "--except", "분ㆍ반기", "--dry-run"]).ok();
    assert_eq!((r["count"].as_u64(), r["skipped"].as_u64()), (Some(2), Some(1)));
    let o = w.path("o.dsd");
    let r = dsd([
        "replace",
        &s(&v),
        "--old",
        "반기",
        "--new",
        "분기",
        "--except",
        "분ㆍ반기",
        "--expect",
        "2",
        "-o",
        &s(&o),
    ])
    .ok();
    assert!(r["changes"][0]["notes"][0].as_str().unwrap().contains("1 occurrence(s)"));
    assert!(contents_of(&o).contains("<P>당분기 분ㆍ반기 검토 분기말</P>"));
}

#[test]
fn apply_runs_structural_ops() {
    let w = Work::new("apply-structure");
    let edits = w.path("edits.json");
    std::fs::write(
        &edits,
        json!([
            {"op": "copy-col", "table": 3, "col": 3, "clear": true},
            {"op": "set-cell", "table": 3, "row": 1, "col": 4, "text": "제 3 기"},
            {"op": "copy-row", "table": 4, "row": 3, "clear": true},
            {"op": "delete-table", "table": 2},
            {"op": "insert-paragraph", "text": "끝", "after_table": 3},
            {"op": "replace", "old": "제 5 기", "new": "제 6 기", "except": ["없음"]},
        ])
        .to_string(),
    )
    .unwrap();
    let o = w.path("o.dsd");
    let r = dsd(["apply", &s(&w.src()), &s(&edits), "-o", &s(&o)]).ok();
    assert_eq!(r["changes"].as_array().unwrap().len(), 6);
    let t = &dsd(["table", &s(&o), "2"]).ok()["tables"][0];
    assert_eq!(t["rows"][0]["cells"][3]["text"], "제 3 기");
    checks_clean(&o, &w.src());
    std::fs::write(&edits, json!([{"op": "insert-paragraph", "text": "x"}]).to_string()).unwrap();
    dsd(["apply", &s(&w.src()), &s(&edits), "-o", &s(&w.path("p.dsd"))]).fails("invalid_argument");
    std::fs::write(&edits, json!([{"op": "replace", "old": "a", "new": "b", "except": "x"}]).to_string()).unwrap();
    dsd(["apply", &s(&w.src()), &s(&edits), "-o", &s(&w.path("p.dsd"))]).fails("invalid_argument");
}

#[test]
fn compare_never_writes_over_its_inputs() {
    let w = Work::new("compare-guard");
    let other = w.path("other.dsd");
    std::fs::copy(w.src(), &other).unwrap();
    let before = std::fs::read(&other).unwrap();
    let run = dsd(["compare", &s(&w.src()), &s(&other), "--format", "html", "-o", &s(&other), "--force"]);
    run.fails("output_exists");
    assert_eq!(std::fs::read(&other).unwrap(), before);
}

#[test]
fn compare_pairs_tables_that_moved() {
    let w = Work::new("compare-moved");
    let xml = w.contents();
    // Swap T3 and T4, changing one figure in T4: T3 anchors the alignment,
    // so the two copies of T4 fall on different sides of it.
    let t3 = xml.find("<TABLE ACLASS=\"NORMAL\" AFIXTABLE=\"N\" BORDER=\"1\" WIDTH=\"626\">").unwrap();
    let t3_end = t3 + xml[t3..].find("</TABLE>").unwrap() + "</TABLE>".len();
    let t4 = xml.rfind("<TABLE ACLASS=\"NORMAL\" AFIXTABLE=\"N\" BORDER=\"1\" WIDTH=\"600\">").unwrap();
    let t4_end = t4 + xml[t4..].find("</TABLE>").unwrap() + "</TABLE>".len();
    assert!(t3_end < t4);
    let changed_t4 = xml[t4..t4_end].replace(">60,000<", ">61,000<");
    let swapped = [&xml[..t3], &changed_t4, &xml[t3_end..t4], &xml[t3..t3_end], &xml[t4_end..]].concat();
    let other = w.variant("other.dsd", &swapped);
    let r = dsd(["compare", &s(&w.src()), &s(&other)]).ok();
    let items = r["items"].as_array().unwrap();
    let moved = items.iter().find(|i| i["base"]["table"] == 4).unwrap();
    assert_eq!((moved["status"].as_str(), moved["moved"].as_bool()), (Some("changed"), Some(true)));
    assert_eq!(moved["other"]["table"], 3);
    assert_eq!(moved["cells"][0]["delta"], "+1,000");
    assert!(items.iter().all(|i| i["kind"] != "table" || i["base"].is_object() && i["other"].is_object()), "{r}");
    assert_eq!(r["summary"]["movedTables"], 1);
}

#[test]
fn compare_keeps_nested_table_cells_apart() {
    let w = Work::new("compare-nested");
    let nested = |a: &str, b: &str| {
        format!(
            "<TD HEIGHT=\"23\" VALIGN=\"MIDDLE\" WIDTH=\"191\">기타\r\n<TABLE BORDER=\"1\" WIDTH=\"200\">\r\n<COLGROUP WIDTH=\"200\">\r\n<COL WIDTH=\"100\"></COL>\r\n<COL WIDTH=\"100\"></COL>\r\n</COLGROUP>\r\n<TBODY>\r\n<TR HEIGHT=\"30\">\r\n<TD HEIGHT=\"23\" WIDTH=\"91\">갑</TD>\r\n<TD HEIGHT=\"23\" WIDTH=\"91\">{a}</TD>\r\n</TR>\r\n<TR HEIGHT=\"30\">\r\n<TD HEIGHT=\"23\" WIDTH=\"91\">을</TD>\r\n<TD HEIGHT=\"23\" WIDTH=\"91\">{b}</TD>\r\n</TR>\r\n</TBODY>\r\n</TABLE>\r\n</TD>"
        )
    };
    let cell = "<TD HEIGHT=\"23\" VALIGN=\"MIDDLE\" WIDTH=\"191\">기타</TD>";
    let base = w.variant("base.dsd", &replace_once(&w.contents(), cell, &nested("1", "23")));
    let other = w.variant("other.dsd", &replace_once(&w.contents(), cell, &nested("12", "3")));
    let r = dsd(["compare", &s(&base), &s(&other)]).ok();
    assert_eq!(r["summary"]["valueChanges"], 2, "{r}");
    let inner = r["items"].as_array().unwrap().iter().find(|i| i["base"]["table"] == 5).unwrap();
    let deltas: Vec<&str> = inner["cells"].as_array().unwrap().iter().map(|c| c["delta"].as_str().unwrap()).collect();
    assert_eq!(deltas, ["+11", "-20"]);
}

#[test]
fn compare_aligns_by_content() {
    let w = Work::new("compare");
    // Other side: a value changed, a row inserted, a column added, a table and
    // a paragraph reworded, and the shareholder table removed.
    let edits = w.path("edits.json");
    std::fs::write(
        &edits,
        json!([
            {"op": "set-cell", "table": 3, "row": 3, "col": 2, "text": "1,600,000"},
            {"op": "copy-row", "table": 3, "row": 4, "clear": true},
            {"op": "set-cell", "table": 3, "row": 5, "col": 1, "text": "   기타자산"},
            {"op": "set-cell", "table": 3, "row": 5, "col": 2, "text": "100,000"},
            {"op": "set-cell", "table": 3, "row": 1, "col": 3, "text": "제 4 기(재작성)"},
            {"op": "set-cell", "table": 3, "row": 4, "col": 1, "text": "   현금및현금성자산(주1)"},
            {"op": "delete-table", "table": 4},
            {"op": "replace", "old": "1. 일반사항", "new": "1. 일반사항 및 개요"},
        ])
        .to_string(),
    )
    .unwrap();
    let other = w.path("other.dsd");
    dsd(["apply", &s(&w.src()), &s(&edits), "-o", &s(&other)]).ok();
    let r = dsd(["compare", &s(&w.src()), &s(&other)]).ok();
    let items = r["items"].as_array().unwrap();
    let t3 = items.iter().find(|i| i["base"]["table"] == 3).unwrap();
    assert_eq!(t3["status"], "changed");
    let cell = t3["cells"].as_array().unwrap().iter().find(|c| c["kind"] == "value").unwrap();
    assert_eq!((cell["base"].as_str(), cell["delta"].as_str()), (Some("R3C2"), Some("+100,000")));
    assert_eq!((cell["rowLabel"].as_str(), cell["rate"].as_str()), (Some("Ⅰ.유동자산"), Some("+6.7%")));
    assert!(t3["rows"].as_array().unwrap().iter().any(|r| r["kind"] == "onlyOther" && r["other"] == 5));
    assert!(items.iter().any(|i| i["base"]["table"] == 4 && i["status"] == "onlyBase"));
    let text = items.iter().find(|i| i["kind"] == "text" && i["status"] == "changed").unwrap();
    assert_eq!(text["text"]["fragments"][0], json!({"base": "", "other": "및 개요"}));
    assert!(items.iter().all(|i| i["status"] != "same"), "same items are listed only with --all");
    let all = dsd(["compare", &s(&w.src()), &s(&other), "--all"]).ok();
    assert!(all["items"].as_array().unwrap().iter().any(|i| i["status"] == "same"));
    assert_eq!(all["summary"]["valueChanges"], r["summary"]["valueChanges"]);

    let txt = dsd(["compare", &s(&w.src()), &s(&other), "--format", "text"]).stdout;
    assert!(
        txt.contains("R3C2 -> R3C2 Ⅰ.유동자산 / 제 5 기: \"1,500,000\" -> \"1,600,000\"  Δ +100,000 (+6.7%)"),
        "{txt}"
    );
    dsd(["compare", &s(&w.src()), &s(&other), "--format", "html"]).fails("invalid_argument");
    let html = w.path("c.html");
    let r = dsd(["compare", &s(&w.src()), &s(&other), "--format", "html", "-o", &s(&html)]).ok();
    assert_eq!(r["format"], "html");
    let page = std::fs::read_to_string(&html).unwrap();
    assert!(page.starts_with("<!doctype html>") && page.contains("<ins>및 개요</ins>"), "{page}");
    // A changed text cell also marks the characters that differ; a changed number is
    // marked as a whole cell only.
    assert!(page.contains("제 4 기<ins>(재작성)</ins></th>"), "{page}");
    // A note-reference-only change is a format change, drawn and counted in its own
    // tone, and its characters are marked too.
    assert!(page.contains("현금및현금성자산<ins>(주1)</ins></td>"), "{page}");
    assert!(page.contains("class=\"d changed fmt\"") && page.contains("data-count=\"fmt\">표기 <b>1</b>"), "{page}");
    assert!(page.contains(">1,600,000</td>") && !page.contains("<ins>1,600,000</ins>"));
    // Every change is numbered once, marked in a pane, and described with both values.
    let data = &page[page.find("id=\"data\">").unwrap() + "id=\"data\">".len()..];
    let changes: Value = serde_json::from_str(&data[..data.find("</script>").unwrap()]).unwrap();
    let changes = changes.as_array().unwrap();
    assert!((0..changes.len()).all(|n| page.contains(&format!(" data-d=\"{n}\""))), "{changes:?}");
    let value = changes.iter().find(|c| c["place"] == "T3 R3C2").unwrap();
    assert_eq!(
        (
            value["s"].as_str(),
            value["old"].as_str(),
            value["new"].as_str(),
            value["dif"].as_str(),
            value["rate"].as_str()
        ),
        (Some("changed"), Some("1,500,000"), Some("1,600,000"), Some("+100,000"), Some("+6.7%"))
    );
    assert!(changes.iter().any(|c| c["s"] == "added" && c["kind"] == "행" && c["place"] == "T3 R5"));
    assert!(changes.iter().any(|c| c["s"] == "removed" && c["kind"] == "표" && c["place"] == "T4"));
    // One pane per document, with one block per item in each, so the panes align; the
    // inserted row stands against a gap.
    let (before, after) = page[page.find("id=\"pb\"").unwrap()..].split_once("id=\"po\"").unwrap();
    let count = |pane: &str, what: &str| pane.matches(what).count();
    assert!(count(before, "class=\"blk ") > 0 && count(before, "class=\"blk ") == count(after, "class=\"blk "));
    assert_eq!((count(before, "<tr class=\"gap\""), count(after, "<tr class=\"gap\"")), (1, 0));
    assert!(page.contains("<col style=\"width:"), "tables keep DART's column widths");
    assert!(!page.contains("http://") && !page.contains("https://"), "the report loads nothing external");
    assert!(
        page.contains("<dt><kbd>J</kbd></dt><dd>다음 변경</dd><dt><kbd>K</kbd></dt><dd>이전 변경</dd>"),
        "J and K are the only stepping keys"
    );
    assert!(!page.contains("<kbd>N</kbd>") && !page.contains("k === 'n'"));
    // The panel's switches name their keys; formatting starts shown. The header
    // holds the panel button and a search of both documents.
    for (id, key) in [("only", 'O'), ("fmt", 'F')] {
        let switch = &page[page.find(&format!("id=\"{id}\"")).expect(id)..];
        assert!(
            switch[..switch.find("</label>").unwrap()].ends_with(&format!("<kbd aria-hidden=\"true\">{key}</kbd>"))
        );
    }
    assert!(page.contains("id=\"fmt\" checked") && page.contains("id=\"panel\" aria-expanded=\"true\""));
    assert!(page.contains("<input type=\"search\" id=\"find\"") && page.contains("role=\"switch\" id=\"findin\""));
    dsd(["compare", &s(&w.src()), &s(&other), "--format", "html", "-o", &s(&html)]).fails("output_exists");

    // Same document: nothing differs.
    let same = dsd(["compare", &s(&w.src()), &s(&w.src())]).ok();
    assert_eq!((same["summary"]["changed"].as_u64(), same["items"].as_array().unwrap().len()), (Some(0), 0));
}

#[test]
fn compare_files_an_added_note_under_its_own_heading() {
    let w = Work::new("compare-note");
    let end = "<PGBRK></PGBRK>\r\n</SECTION-2>";
    let added = format!("<P>2. 우발부채</P>\r\n<P>계류 중인 소송 사건의 가액은 120백만원입니다.</P>\r\n{end}");
    let other = w.variant("other.dsd", &replace_once(&w.contents(), end, &added));
    let sections = |a: &std::path::Path, b: &std::path::Path| -> Vec<(String, String)> {
        let text = |v: &Value| v.as_str().unwrap().to_owned();
        let r = dsd(["compare", &s(a), &s(b)]).ok();
        r["items"].as_array().unwrap().iter().map(|i| (text(&i["status"]), text(&i["section"]))).collect()
    };
    let expect = |status: &str| vec![(status.to_owned(), "2. 우발부채".to_owned()); 2];
    assert_eq!(sections(&w.src(), &other), expect("onlyOther"));
    assert_eq!(sections(&other, &w.src()), expect("onlyBase"));

    // Numbering restarts in a new region, so a heading can repeat: the added
    // note is its own even though the first "1. 일반사항" pairs.
    let end = "</SECTION-1>\r\n</BODY>";
    let shared = "<SECTION-1 ACLASS=\"MANDATORY\">\r\n<TITLE ATOC=\"Y\">부록</TITLE>\r\n<P>양쪽에 있는 문단입니다.</P>\r\n</SECTION-1>\r\n";
    let added = "<SECTION-1 ACLASS=\"MANDATORY\">\r\n<TITLE ATOC=\"Y\">별첨</TITLE>\r\n<P>1. 일반사항</P>\r\n<P>새로 더한 문단입니다.</P>\r\n</SECTION-1>\r\n";
    let base = w.variant("base2.dsd", &replace_once(&w.contents(), end, &format!("</SECTION-1>\r\n{shared}</BODY>")));
    let other =
        w.variant("other2.dsd", &replace_once(&w.contents(), end, &format!("</SECTION-1>\r\n{shared}{added}</BODY>")));
    let only: Vec<String> =
        sections(&base, &other).into_iter().filter(|(status, _)| status == "onlyOther").map(|p| p.1).collect();
    assert_eq!(only, ["별첨", "1. 일반사항", "1. 일반사항"]);
}

#[test]
fn compare_report_gaps_respect_row_spans() {
    let w = Work::new("compare-span");
    // A cell spanning both rows below the header, then a row inserted inside the span.
    let xml = w.contents();
    let at = xml.find(">홍길동</TD>").unwrap();
    let open = xml[..at].rfind("<TD").unwrap();
    let base_xml = format!("{}<TD ROWSPAN=\"2\"{}", &xml[..open], &xml[open + 3..]).replacen(
        "<TD HEIGHT=\"23\" VALIGN=\"MIDDLE\" WIDTH=\"191\">기타</TD>\r\n",
        "",
        1,
    );
    let row = "<TR ACOPY=\"Y\" ADELETE=\"Y\" HEIGHT=\"30\">\r\n<TE ACODE=\"SH5_NM\" ALIGN=\"RIGHT\" HEIGHT=\"23\" VALIGN=\"MIDDLE\" WIDTH=\"191\">";
    let inserted = format!(
        "{row}7,777</TE>\r\n<TD ALIGN=\"RIGHT\" HEIGHT=\"23\" VALIGN=\"MIDDLE\" WIDTH=\"191\">7.00%</TD>\r\n</TR>\r\n\r\n{row}40,000<"
    );
    let other_xml = replace_once(&base_xml, &format!("{row}40,000<"), &inserted).replacen(
        "<TD ROWSPAN=\"2\"",
        "<TD ROWSPAN=\"3\"",
        1,
    );
    let (base, other) = (w.variant("base.dsd", &base_xml), w.variant("other.dsd", &other_xml));
    let html = w.path("c.html");
    dsd(["compare", &s(&base), &s(&other), "--format", "html", "-o", &s(&html)]).ok();
    let page = std::fs::read_to_string(&html).unwrap();
    let (before, _) = page[page.find("id=\"pb\"").unwrap()..].split_once("id=\"po\"").unwrap();
    // The spanning cell covers the gap, and the gap fills the other two columns.
    let gap = &before[before.find("<tr class=\"gap\"").unwrap()..];
    assert!(gap[..gap.find("</tr>").unwrap()].ends_with("<td colspan=\"2\"></td>"), "{before}");
    assert!(before.contains("rowspan=\"3\""), "{before}");
}

#[test]
fn compare_matches_columns_by_header_and_moved_rows() {
    let w = Work::new("compare-cols");
    let edits = w.path("edits.json");
    std::fs::write(
        &edits,
        json!([
            {"op": "copy-col", "table": 3, "col": 2},
            {"op": "set-cell", "table": 3, "row": 1, "col": 2, "text": "제 6 기"},
            {"op": "copy-row", "table": 3, "row": 3},
            {"op": "delete-row", "table": 3, "row": 3},
        ])
        .to_string(),
    )
    .unwrap();
    let other = w.path("other.dsd");
    dsd(["apply", &s(&w.src()), &s(&edits), "-o", &s(&other)]).ok();
    let r = dsd(["compare", &s(&w.src()), &s(&other)]).ok();
    let t3 = r["items"].as_array().unwrap().iter().find(|i| i["base"]["table"] == 3).unwrap().clone();
    assert_eq!(t3["columns"], json!([{"kind": "onlyOther", "other": 2, "header": "제 6 기"}]));
    assert!(t3["cells"].as_array().is_none_or(Vec::is_empty), "{t3}");
}

#[test]
fn compare_report_marks_added_columns_that_every_row_merges() {
    let w = Work::new("compare-merged-cols");
    // Two columns added to the balance sheet, merged into one cell in each row.
    let xml = w.contents();
    let start = xml.find("<TABLE ACLASS=\"NORMAL\" AFIXTABLE=\"N\" BORDER=\"1\" WIDTH=\"626\">").unwrap();
    let end = start + xml[start..].find("</TABLE>").unwrap();
    let col = "<COL WIDTH=\"50\"></COL>\r\n";
    let table = xml[start..end]
        .replace("</COLGROUP>", &format!("{col}{col}</COLGROUP>"))
        .replace("</TR>", "<TD COLSPAN=\"2\" HEIGHT=\"23\" WIDTH=\"91\">비고</TD>\r\n</TR>");
    let other = w.variant("other.dsd", &format!("{}{table}{}", &xml[..start], &xml[end..]));
    let html = w.path("c.html");
    let r = dsd(["compare", &s(&w.src()), &s(&other), "--format", "html", "-o", &s(&html)]).ok();
    assert_eq!(r["summary"]["columnChanges"], 2, "{r}");
    let page = std::fs::read_to_string(&html).unwrap();
    assert!(page.contains("colspan=\"2\" class=\"d added\" data-d=\"0 1\""), "{page}");
}

#[test]
fn compare_report_lists_a_run_of_unchanged_sections_as_one_line() {
    let w = Work::new("compare-run");
    let edits = w.path("edits.json");
    std::fs::write(&edits, json!([{"op": "set-cell", "table": 4, "row": 3, "col": 2, "text": "61,000"}]).to_string())
        .unwrap();
    let other = w.path("other.dsd");
    dsd(["apply", &s(&w.src()), &s(&edits), "-o", &s(&other)]).ok();
    let html = w.path("c.html");
    dsd(["compare", &s(&w.src()), &s(&other), "--format", "html", "-o", &s(&html)]).ok();
    let page = std::fs::read_to_string(&html).unwrap();
    let nav = &page[page.find("<nav").unwrap()..page.find("</nav>").unwrap()];
    // The four sections before the changed note fold into one closed line that
    // still holds a row for each, and the changed note stands outside it.
    let run = &nav[nav.find("<div class=\"run\">").expect("folded run")..];
    let run = &run[..run.find("</div>").unwrap()];
    assert!(run.contains("aria-expanded=\"false\"") && run.contains("같은 항목 4개"), "{nav}");
    assert_eq!(run.matches("class=\"same\"").count(), 4, "{nav}");
    assert!(
        !run.contains("일반사항") && nav.contains("<span class=\"no\">1</span><span class=\"t\">일반사항"),
        "{nav}"
    );
}

#[test]
fn apply_runs_edits_in_order() {
    let w = Work::new("apply");
    let edits = w.path("edits.json");
    std::fs::write(
        &edits,
        json!([
            {"op": "copy-row", "table": 4, "row": 3, "clear": true},
            {"op": "set-cell", "table": 4, "row": 4, "col": 1, "text": "김철수"},
            {"op": "replace", "old": "제 5 기", "new": "제 6 기", "table": 3},
        ])
        .to_string(),
    )
    .unwrap();
    let r = dsd(["apply", &s(&w.src()), &s(&edits), "-o", &s(&w.path("o.dsd"))]).ok();
    assert_eq!(r["changes"].as_array().unwrap().len(), 3);
    let diff = dsd(["diff", &s(&w.src()), &s(&w.path("o.dsd")), "--format", "text"]).stdout;
    assert!(diff.contains("\"제 5 기\" -> \"제 6 기\""));
    assert!(diff.contains("\"김철수\""));
}

fn diff_lines(a: &std::path::Path, b: &std::path::Path) -> Vec<String> {
    dsd(["diff", &s(a), &s(b), "--format", "text"])
        .stdout
        .lines()
        .filter(|l| l.starts_with("+ ") || l.starts_with("- ") || l.starts_with("~ "))
        .map(str::to_owned)
        .collect()
}

#[test]
fn diff_reports_inserted_row_at_its_coordinates() {
    let w = Work::new("diffrow");
    let xml = w.contents().replacen(
        "WIDTH=\"176\">500,000</TD>\r\n</TR>\r\n\r\n<TR ACOPY=\"N\"",
        "WIDTH=\"176\"></TD>\r\n</TR>\r\n\r\n<TR ACOPY=\"N\"",
        1,
    );
    let tail: String = (0..40).map(|i| format!("<P>꼬리 {i}</P>\r\n")).collect();
    let xml = xml.replacen("<PGBRK></PGBRK>\r\n</SECTION-2>", &format!("{tail}<PGBRK></PGBRK>\r\n</SECTION-2>"), 1);
    let base = w.variant("base.dsd", &xml);
    let edits = w.path("edits.json");
    std::fs::write(
        &edits,
        json!([
            {"op": "copy-row", "table": 3, "row": 5, "clear": true},
            {"op": "set-cell", "table": 3, "row": 6, "col": 1, "text": "   테스트"},
            {"op": "set-cell", "table": 3, "row": 6, "col": 2, "text": "(1,000)"},
        ])
        .to_string(),
    )
    .unwrap();
    let out = w.path("o.dsd");
    dsd(["apply", &s(&base), &s(&edits), "-o", &s(&out)]).ok();
    assert_eq!(diff_lines(&base, &out), ["+ T3R6C1 TD \"   테스트\"", "+ T3R6C2 TD \"(1,000)\"", "+ T3R6C3 TD \"\""]);
    let b = w.path("b.dsd");
    dsd(["delete-row", &s(&out), "--table", "3", "--row", "6", "-o", &s(&b)]).ok();
    let removed: Vec<String> = diff_lines(&out, &b).iter().map(|l| l.chars().take(9).collect()).collect();
    assert_eq!(removed, ["- T3R6C1 ", "- T3R6C2 ", "- T3R6C3 "]);
    let c = w.path("c.dsd");
    set_cell(&base, &c, "3", "3", "2", "999").ok();
    let text = dsd(["diff", &s(&base), &s(&c), "--format", "text"]).stdout;
    assert!(text.contains("~ T3R3C2 -> T3R3C2  \"1,500,000\" -> \"999\""));
    assert!(text.contains("1 changed block(s)"));
}

#[test]
fn diff_pairs_edited_row_next_to_inserted_row() {
    let w = Work::new("diffpair");
    let changes = |edits: Value| {
        let path = w.path("edits.json");
        std::fs::write(&path, edits.to_string()).unwrap();
        let out = w.path("adj.dsd");
        dsd(["apply", &s(&w.src()), &s(&path), "-o", &s(&out), "--force"]).ok();
        diff_lines(&w.src(), &out)
    };
    assert_eq!(
        changes(json!([
            {"op": "copy-row", "table": 3, "row": 4, "clear": true},
            {"op": "set-cell", "table": 3, "row": 5, "col": 1, "text": "   기타"},
            {"op": "set-cell", "table": 3, "row": 6, "col": 2, "text": "1,600,000"},
        ])),
        [
            "+ T3R5C1 TD \"   기타\"",
            "+ T3R5C2 TD \"\"",
            "+ T3R5C3 TD \"\"",
            "~ T3R5C2 -> T3R6C2  \"500,000\" -> \"1,600,000\"",
        ]
    );
    assert_eq!(
        changes(json!([
            {"op": "set-cell", "table": 3, "row": 5, "col": 3, "text": "X"},
            {"op": "copy-row", "table": 3, "row": 5, "clear": true},
            {"op": "set-cell", "table": 3, "row": 6, "col": 1, "text": "x"},
        ])),
        ["~ T3R5C3 -> T3R5C3  \"500,000\" -> \"X\"", "+ T3R6C1 TD \"x\"", "+ T3R6C2 TD \"\"", "+ T3R6C3 TD \"\""]
    );
}

#[test]
fn output_guards() {
    let w = Work::new("guards");
    set_cell(&w.src(), &w.src(), "3", "4", "2", "1").fails("output_exists");
    std::fs::write(w.path("o.dsd"), b"keep").unwrap();
    set_cell(&w.src(), &w.path("o.dsd"), "3", "4", "2", "1").fails("output_exists");
    assert_eq!(std::fs::read(w.path("o.dsd")).unwrap(), b"keep");
}

// ---------------------------------------------------------------------------
// extract and pack

#[test]
fn extract_pack_round_trip_is_byte_identical() {
    let w = Work::new("roundtrip");
    let work = w.path("work");
    let r = dsd(["extract", &s(&w.src()), &s(&work)]).ok();
    assert_eq!(r["members"].as_array().unwrap().len(), 3);
    let r = dsd(["pack", &s(&work), &s(&w.src()), "-o", &s(&w.path("o.dsd"))]).ok();
    assert_eq!(r["changedMembers"], json!([]));
    assert_eq!(std::fs::read(w.path("o.dsd")).unwrap(), std::fs::read(w.src()).unwrap());
}

#[test]
fn pack_refuses_structural_damage_line_endings_and_bom() {
    let w = Work::new("packguards");
    let work = w.path("work");
    dsd(["extract", &s(&w.src()), &s(&work)]).ok();
    let xml = std::fs::read_to_string(work.join("contents.xml")).unwrap();
    let pack = || dsd(["pack", &s(&work), &s(&w.src()), "-o", &s(&w.path("o.dsd"))]);

    std::fs::write(work.join("contents.xml"), xml.replacen("COLSPAN=\"2\"", "COLSPAN=\"3\"", 1)).unwrap();
    let e = pack().fails("structural_error");
    assert!(e["issues"].to_string().contains("table-grid"));
    assert!(!w.path("o.dsd").exists());

    std::fs::write(work.join("contents.xml"), xml.replace("\r\n", "\n")).unwrap();
    assert!(pack().fails("structural_error")["issues"].to_string().contains("line-endings"));

    std::fs::write(work.join("contents.xml"), format!("\u{feff}{xml}")).unwrap();
    assert!(pack().error_text().contains("BOM"));
}

#[test]
fn zip_comments_and_extra_fields_survive() {
    let w = Work::new("comments");
    let mut bytes = support::fixture_bytes();
    // Give the archive a comment: patch the end record's comment length and append it.
    let n = bytes.len();
    bytes[n - 2..].copy_from_slice(&12u16.to_le_bytes());
    bytes.extend_from_slice(b"archive note");
    std::fs::write(w.path("c.dsd"), &bytes).unwrap();
    set_cell(&w.path("c.dsd"), &w.path("o.dsd"), "3", "4", "2", "1").ok();
    assert_eq!(dsd::read_archive(&w.path("o.dsd")).unwrap().comment, b"archive note");
}

#[test]
fn read_extract_and_check_guards() {
    let w = Work::new("readguards");
    let run = dsd(["read", &s(&w.src()), "-o", &s(&w.src()), "--force"]);
    run.fails("output_exists");
    assert!(run.error_text().contains("source"));
    let run = dsd(["extract", &s(&w.src()), &s(&w.src())]);
    assert!(run.error_text().contains("not a directory"));
    let run = dsd(["check", &s(&w.src()), "--schema-dir", &s(&w.path("missing"))]);
    run.fails("file_not_found");
    assert!(run.error_text().contains("schema directory not found"));
}

// ---------------------------------------------------------------------------
// unverified content

fn note_variant(w: &Work) -> std::path::PathBuf {
    w.variant("note.dsd", &replace_once(&w.contents(), "<P>1. 일반사항</P>", "<NOTE><P>1. 일반사항</P></NOTE>"))
}

fn emphasis_in_table(w: &Work) -> std::path::PathBuf {
    let cell = "<TD HEIGHT=\"23\" VALIGN=\"MIDDLE\" WIDTH=\"247\">Ⅰ.유동자산</TD>";
    let xml = replace_once(&w.contents(), cell, &cell.replace(">Ⅰ.유동자산<", "><EMPHASIS>Ⅰ.유동자산</EMPHASIS><"));
    w.variant("emphasis.dsd", &xml)
}

#[test]
fn readers_flag_unverified_elements() {
    let w = Work::new("flag");
    let v = note_variant(&w);
    let r = dsd(["check", &s(&v), "--no-schema"]).ok();
    assert!(r.to_string().contains("unverified-element"));
    assert!(r.to_string().contains("<NOTE> x1"));
    let text = dsd(["read", &s(&v), "--format", "text"]).stdout;
    assert!(text.contains("# unverified: [\"NOTE\"]"));
    assert!(text.contains(" SECTION-2/NOTE\n"), "{text}");
    let f = dsd(["find", &s(&v), "일반사항"]).ok();
    assert_eq!(f["matches"][0]["unverified"], json!(["NOTE"]));
    assert!(dsd(["find", &s(&v), "일반사항", "--format", "text"]).stdout.contains("[unverified NOTE]"));
    assert!(dsd(["outline", &s(&v), "--all", "--format", "text"]).stdout.contains("<NOTE> unverified element"));
    let t = dsd(["table", &s(&emphasis_in_table(&w)), "3"]);
    assert_eq!(t.json()["warnings"][0]["code"], "unverified-table");
    assert!(
        dsd(["table", &s(&emphasis_in_table(&w)), "3", "--format", "text"])
            .stdout
            .contains("warning: contains unverified <EMPHASIS>")
    );
}

#[test]
fn edits_refuse_unverified_targets() {
    let w = Work::new("refuse");
    let v = note_variant(&w);
    let r = dsd(["replace", &s(&v), "--old", "일반사항", "--new", "X", "--dry-run"]).ok();
    assert_eq!(r["occurrences"][0]["unverified"], json!(["NOTE"]));
    let run = dsd(["replace", &s(&v), "--old", "일반사항", "--new", "X", "-o", &s(&w.path("o.dsd"))]);
    run.fails("unverified_content");
    assert!(run.error_text().contains("extract -> edit -> pack"));
    assert!(!w.path("o.dsd").exists());
    dsd(["replace", &s(&v), "--old", "첫 문단", "--new", "첫째 문단", "-o", &s(&w.path("o.dsd"))]).ok();

    let t = emphasis_in_table(&w);
    for args in [vec!["set-cell", "--col", "2", "--text", "1"], vec!["copy-row"], vec!["delete-row"]] {
        let mut full = vec![
            args[0].to_owned(),
            s(&t),
            "-o".into(),
            s(&w.path("t.dsd")),
            "--table".into(),
            "3".into(),
            "--row".into(),
            "4".into(),
        ];
        full.extend(args[1..].iter().map(|a| (*a).to_owned()));
        let run = dsd(&full);
        run.fails("unverified_content");
        assert!(run.error_text().contains("T3 contains <EMPHASIS>"));
    }
    set_cell(&t, &w.path("t.dsd"), "4", "3", "1", "X").ok();
}

#[test]
fn edits_refuse_tables_inside_unverified_containers() {
    let w = Work::new("container");
    let tail = "</TABLE>\r\n\r\n<IMAGE>";
    let xml = replace_once(&w.contents(), "<P>1. 일반사항</P>", "<P>1. 일반사항</P><NOTE>");
    let v = w.variant("nt.dsd", &replace_once(&xml, tail, "</TABLE></NOTE>\r\n\r\n<IMAGE>"));
    let o = s(&w.path("n.dsd"));
    for args in [
        vec!["set-cell", &s(&v), "-o", &o, "--table", "4", "--row", "3", "--col", "1", "--text", "X"],
        vec!["copy-row", &s(&v), "-o", &o, "--table", "4", "--row", "3"],
        vec!["delete-row", &s(&v), "-o", &o, "--table", "4", "--row", "3"],
        vec!["replace", &s(&v), "-o", &o, "--old", "홍길동", "--new", "X"],
        vec!["replace", &s(&v), "-o", &o, "--old", "홍길동", "--new", "X", "--table", "4"],
    ] {
        dsd(&args).fails("unverified_content");
    }
    let edits = w.path("edits.json");
    std::fs::write(&edits, json!([{"op": "replace", "old": "홍길동", "new": "X", "table": 4}]).to_string()).unwrap();
    dsd(["apply", &s(&v), &s(&edits), "-o", &o]).fails("unverified_content");
    assert!(!w.path("n.dsd").exists());
    let r = dsd(["replace", &s(&v), "--old", "홍길동", "--new", "X", "--table", "4", "--dry-run"]).ok();
    assert_eq!(r["occurrences"][0]["unverified"], json!(["NOTE"]));
    assert!(dsd(["table", &s(&v), "4", "--format", "text"]).stdout.contains("warning: lies inside unverified <NOTE>"));
}

#[test]
fn replace_refuses_unverified_before_counting() {
    let w = Work::new("before-count");
    let run = dsd([
        "replace",
        &s(&note_variant(&w)),
        "--old",
        "일반사항",
        "--new",
        "X",
        "--expect",
        "3",
        "-o",
        &s(&w.path("o.dsd")),
    ]);
    run.fails("unverified_content");
    assert!(!run.error_text().contains("expected 3"));
}

fn renamed_section(w: &Work, level: u8) -> std::path::PathBuf {
    let xml = w
        .contents()
        .replace("<SECTION-2 ", &format!("<SECTION-{level} "))
        .replace("</SECTION-2>", &format!("</SECTION-{level}>"));
    w.variant(&format!("section{level}.dsd"), &xml)
}

#[test]
fn unverified_section_keeps_its_outline_title() {
    let w = Work::new("section8");
    let out = dsd(["outline", &s(&renamed_section(&w, 8)), "--format", "text"]).stdout;
    assert!(out.contains("SECTION-8 재무상태표 [unverified element]"));
}

#[test]
fn schema_equivalent_elements_are_editable() {
    let w = Work::new("section4");
    let deep = renamed_section(&w, 4);
    assert_eq!(dsd(["check", &s(&deep), "--no-schema"]).ok()["issues"], json!([]));
    assert!(dsd(["outline", &s(&deep), "--format", "text"]).stdout.contains("SECTION-4 재무상태표\n"));
    let r = dsd(["read", &s(&deep)]).ok();
    assert!(text_rows(&r).contains(&("SECTION-4/TITLE".into(), "재무상태표".into())));
    assert_eq!(r["unverified"], json!([]));
    set_cell(&deep, &w.path("a.dsd"), "3", "4", "2", "1,100,000").ok();
    dsd(["replace", &s(&deep), "--old", "1. 일반사항", "--new", "1. 일반 사항", "-o", &s(&w.path("b.dsd"))]).ok();
    let footed = w.variant("tfoot.dsd", &w.contents().replacen("</TBODY>", "</TBODY>\r\n<TFOOT></TFOOT>", 1));
    assert_eq!(dsd(["check", &s(&footed), "--no-schema"]).ok()["issues"], json!([]));
}

#[test]
fn unverified_elements_inside_scaffolding_are_ignored() {
    let w = Work::new("scaffold");
    let comment = "<COMMENT>◆click◆ 예시: 정정 안내 문단 삽입</COMMENT>";
    let v = w.variant(
        "s.dsd",
        &replace_once(&w.contents(), comment, &comment.replace("◆click◆", "<EMPHASIS>◆click◆</EMPHASIS>")),
    );
    assert_eq!(dsd(["check", &s(&v), "--no-schema"]).ok()["issues"], json!([]));
    assert_eq!(dsd(["read", &s(&v)]).ok()["unverified"], json!([]));
}

#[test]
fn unverified_schema_blocks_edits() {
    let w = Work::new("schema9");
    let v = w.variant(
        "s.dsd",
        &w.contents().replace("noNamespaceSchemaLocation=\"dart4.xsd\"", "noNamespaceSchemaLocation=\"dart9.xsd\""),
    );
    assert!(dsd(["check", &s(&v), "--no-schema"]).ok().to_string().contains("unverified-schema"));
    assert_eq!(dsd(["read", &s(&v)]).ok()["unverified"], json!(["schema dart9.xsd"]));
    let run = set_cell(&v, &w.path("o.dsd"), "3", "4", "2", "1");
    run.fails("unverified_content");
    assert!(run.error_text().contains("schema dart9.xsd"));
    let run = dsd(["replace", &s(&v), "--old", "첫 문단", "--new", "X", "-o", &s(&w.path("o.dsd"))]);
    assert!(run.error_text().contains("schema dart9.xsd"));
}

#[test]
fn raw_route_handles_unverified_elements() {
    let w = Work::new("rawroute");
    let v = note_variant(&w);
    let work = w.path("work");
    dsd(["extract", &s(&v), &s(&work)]).ok();
    let xml = std::fs::read_to_string(work.join("contents.xml")).unwrap();
    std::fs::write(work.join("contents.xml"), xml.replace("<P>1. 일반사항</P>", "<P>1. 일반 사항</P>")).unwrap();
    let r = dsd(["pack", &s(&work), &s(&v), "-o", &s(&w.path("o.dsd"))]).ok();
    assert_eq!(r["changedMembers"], json!(["contents.xml"]));
    assert!(contents_of(&w.path("o.dsd")).contains("<NOTE><P>1. 일반 사항</P></NOTE>"));
    assert!(dsd(["diff", &s(&v), &s(&w.path("o.dsd")), "--format", "text"]).stdout.contains("일반 사항"));
}

// ---------------------------------------------------------------------------
// safety

#[test]
fn rejects_doctype() {
    let w = Work::new("doctype");
    let bad = w.zip(
        "bad.dsd",
        &[
            (b"contents.xml".to_vec(), b"<!DOCTYPE x [<!ENTITY a \"b\">]><DOCUMENT/>".to_vec()),
            (b"meta.xml".to_vec(), b"<METAINFO/>".to_vec()),
        ],
    );
    let e = dsd(["check", &s(&bad), "--no-schema"]).fails("check_failed");
    let _ = e;
    assert!(dsd(["check", &s(&bad), "--no-schema"]).stdout.contains("DOCTYPE"));
}

#[test]
fn rejects_path_traversal() {
    let w = Work::new("traversal");
    let bad = w.zip("bad.dsd", &[(b"../contents.xml".to_vec(), b"<DOCUMENT/>".to_vec())]);
    let run = dsd(["inspect", &s(&bad)]);
    run.fails("invalid_archive");
    assert!(run.error_text().contains("unsafe member path"));
}

#[test]
fn reports_missing_image() {
    let w = Work::new("noimage");
    let bad = w.zip(
        "bad.dsd",
        &[
            (b"contents.xml".to_vec(), support::crlf(&support::source("contents.xml"))),
            (b"meta.xml".to_vec(), support::crlf(&support::source("meta.xml"))),
        ],
    );
    let run = dsd(["check", &s(&bad), "--no-schema"]);
    let v = run.json();
    assert_eq!(v["error"]["code"], "check_failed");
    assert!(v["result"]["issues"].to_string().contains("image-missing"));
}

#[test]
fn rejects_corrupt_archives() {
    let w = Work::new("corrupt");
    std::fs::write(w.path("x.dsd"), b"not a zip").unwrap();
    dsd(["inspect", &s(&w.path("x.dsd"))]).fails("invalid_archive");
    let mut bytes = support::fixture_bytes();
    // Past the 30-byte local header and the 12-byte name: the compressed data.
    bytes[30 + 12 + 5] ^= 0xff;
    std::fs::write(w.path("y.dsd"), &bytes).unwrap();
    dsd(["inspect", &s(&w.path("y.dsd"))]).fails("invalid_archive");
}

// ---------------------------------------------------------------------------
// resource bounds

#[test]
fn huge_spans_stay_bounded() {
    let w = Work::new("hugespan");
    let xml = replace_once(
        &w.contents(),
        "<TD HEIGHT=\"23\" VALIGN=\"MIDDLE\" WIDTH=\"191\">홍길동</TD>",
        "<TD COLSPAN=\"100000000000\">홍길동</TD>",
    );
    let v = w.variant("span.dsd", &xml);
    let run = dsd(["check", &s(&v), "--no-schema"]);
    assert!(run.json()["result"]["issues"].to_string().contains("table-grid"));
    let no_colgroup = w.variant(
        "nocols.dsd",
        &replace_once(
            &w.contents(),
            "<P>1. 일반사항</P>",
            "<TABLE><TBODY><TR><TD COLSPAN=\"100000000000000\">x</TD></TR></TBODY></TABLE>",
        ),
    );
    let run = dsd(["check", &s(&no_colgroup), "--no-schema"]);
    assert!(run.json()["result"]["issues"].to_string().contains("grid is limited"));
}

#[test]
fn deep_nesting_is_refused() {
    let w = Work::new("deep");
    let deep = format!("<P>{}x{}</P>", "<SPAN>".repeat(5000), "</SPAN>".repeat(5000));
    let v = w.variant("deep.dsd", &replace_once(&w.contents(), "<P>1. 일반사항</P>", &deep));
    dsd(["read", &s(&v)]).fails("invalid_xml");
    assert!(dsd(["check", &s(&v), "--no-schema"]).stdout.contains("nested too deeply"));
}

#[test]
fn non_utf8_declarations_are_refused() {
    let w = Work::new("encoding");
    let v = w.variant("enc.dsd", &w.contents().replacen("encoding=\"utf-8\"", "encoding=\"EUC-KR\"", 1));
    let run = dsd(["read", &s(&v)]);
    run.fails("invalid_xml");
    assert!(run.error_text().contains("must be UTF-8"));
}

#[test]
fn find_stops_at_the_limit_like_the_helper() {
    let w = Work::new("findlimit");
    let r = dsd(["find", &s(&w.src()), "000", "--limit", "2"]).ok();
    assert_eq!(r["matches"].as_array().unwrap().len(), 2);
    assert_eq!(r["limited"], true);
}

#[test]
fn oversized_declared_grids_are_reported_not_built() {
    let w = Work::new("biggrid");
    let cols = "<COL WIDTH=\"1\"></COL>".repeat(2000);
    let rows = "<TR></TR>".repeat(2000);
    let table = format!("<TABLE><COLGROUP>{cols}</COLGROUP><TBODY>{rows}</TBODY></TABLE>");
    let v = w.variant("big.dsd", &replace_once(&w.contents(), "<P>1. 일반사항</P>", &table));
    let run = dsd(["check", &s(&v), "--no-schema"]);
    assert!(run.json()["result"]["issues"].to_string().contains("grid limit"));
    let issues = run.json()["result"]["issues"].as_array().unwrap().len();
    assert!(issues < 50, "{issues} issues");
    dsd(["table", &s(&v), "4"]).fails("invalid_argument");
    // Many malformed rows report a bounded problem list.
    let ragged = format!(
        "<TABLE><COLGROUP>{}</COLGROUP><TBODY>{}</TBODY></TABLE>",
        "<COL WIDTH=\"1\"></COL>".repeat(3),
        "<TR></TR>".repeat(500)
    );
    let v = w.variant("ragged.dsd", &replace_once(&w.contents(), "<P>1. 일반사항</P>", &ragged));
    let run = dsd(["check", &s(&v), "--no-schema"]);
    let text = run.json()["result"]["issues"].to_string();
    assert!(text.contains("more grid problem(s)"), "{text}");
}

#[test]
fn check_against_keeps_issues_when_the_edit_does_not_parse() {
    let w = Work::new("against-broken");
    let broken = w.variant("broken.dsd", &w.contents().replacen("</DOCUMENT>", "", 1));
    let run = dsd(["check", &s(&broken), "--against", &s(&w.src()), "--no-schema"]);
    let v = run.json();
    assert_eq!(v["error"]["code"], "check_failed");
    assert!(v["result"]["issues"].to_string().contains("contents-xml"));
}

#[test]
fn malformed_xml_declarations_are_refused() {
    let w = Work::new("decl");
    let v = w.variant("decl.dsd", &w.contents().replacen("<?xml version=\"1.0\" encoding=\"utf-8\"?>", "<?xml?>", 1));
    assert!(dsd(["check", &s(&v), "--no-schema"]).stdout.contains("contents-xml"));
}

// ---------------------------------------------------------------------------
// xlsx

/// The fixture plus a statement title table and a notes region with a
/// heading after a line break and a nested table.
fn xlsx_variant(w: &Work) -> std::path::PathBuf {
    let statement = "<TABLE BORDER=\"0\"><COLGROUP><COL WIDTH=\"600\"></COL></COLGROUP><TBODY><TR><TD>손 익 계 산 서</TD></TR></TBODY></TABLE>\r\n\
<TABLE BORDER=\"1\"><COLGROUP><COL WIDTH=\"200\"></COL><COL WIDTH=\"150\"></COL></COLGROUP>\
<THEAD><TR><TH>과 목</TH><TH>제 5 기</TH></TR></THEAD><TBODY>\
<TR><TD>매출액</TD><TD>(1,234)</TD></TR>\
<TR><TD>매출원가</TD><TD>△500</TD></TR>\
<TR><TD>기타</TD><TD>-</TD></TR>\
<TR><TD>주석</TD><TD>5,6,32</TD></TR>\
<TR><TD>연도</TD><TD>2025</TD></TR>\
<TR><TD>표시</TD><TD>1,234 (*1)</TD></TR>\
<TR><TD>비율</TD><TD>12.5%</TD></TR>\
</TBODY></TABLE>\r\n";
    let notes = "<SECTION-2><TITLE>주 석</TITLE>\r\n<P>1. 일반사항</P>\r\n<P>회사는 설립되었습니다.&amp;cr;2. 금융상품</P>\r\n\
<TABLE><COLGROUP><COL WIDTH=\"100\"></COL><COL WIDTH=\"100\"></COL></COLGROUP><TBODY><TR><TD>바깥</TD><TD><P>위</P>\
<TABLE><COLGROUP><COL WIDTH=\"80\"></COL></COLGROUP><TBODY><TR><TD>1,000</TD></TR></TBODY></TABLE></TD></TR></TBODY></TABLE>\r\n\
</SECTION-2>\r\n";
    let xml = replace_once(&w.contents(), "</SECTION-2>", &format!("</SECTION-2>\r\n{statement}{notes}"));
    w.variant("xlsx.dsd", &xml)
}

fn open_xlsx(path: &std::path::Path) -> calamine::Xlsx<std::io::BufReader<std::fs::File>> {
    calamine::open_workbook(path).unwrap()
}

/// (row, col) of grid cell (R, C) of a table, from its envelope entry.
fn grid_origin(entry: &Value) -> (String, u32, u32) {
    let range = entry["range"].as_str().unwrap();
    let first = range.split(':').next().unwrap();
    let letters: String = first.chars().take_while(char::is_ascii_uppercase).collect();
    let row: u32 = first[letters.len()..].parse().unwrap();
    let col = letters.bytes().fold(0u32, |n, b| n * 26 + u32::from(b - b'A' + 1));
    (entry["sheet"].as_str().unwrap().to_owned(), row - 1, col - 1)
}

#[test]
fn xlsx_exports_sheets_typed_cells_merges_and_names() {
    use calamine::{Data, Reader};
    let w = Work::new("xlsx");
    let src = xlsx_variant(&w);
    let out = w.path("out.xlsx");
    let run = dsd(["xlsx", &s(&src), "-o", &s(&out)]);
    let r = run.ok();
    assert!(run.stderr.is_empty());
    let sheets: Vec<(&str, &str)> = r["sheets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| (s["name"].as_str().unwrap(), s["kind"].as_str().unwrap()))
        .collect();
    assert_eq!(
        sheets,
        [
            ("총괄표", "index"),
            ("표지", "cover"),
            ("독립된 감사인의 감사보고서", "section"),
            ("(첨부)재 무 제 표", "section"),
            ("재무상태표", "statement"),
            ("손익계산서", "statement"),
            ("주 석", "section"),
            ("주석1", "note"),
            ("주석2", "note"),
        ]
    );
    assert_eq!(r["sheets"][8]["title"], "2. 금융상품");
    assert_eq!(r["counts"]["tables"], 8);
    assert_eq!(r["counts"]["sheets"], 9);
    let bytes = std::fs::read(&out).unwrap();
    assert_eq!(r["bytes"], bytes.len());
    assert_eq!(r["sha256"].as_str().unwrap().len(), 64);
    let tables = r["tables"].as_array().unwrap();
    assert_eq!(tables.iter().map(|t| t["table"].as_u64().unwrap()).collect::<Vec<_>>(), (1..=8).collect::<Vec<_>>());
    assert_eq!(tables[5]["sheet"], "손익계산서");
    assert_eq!(tables[5]["name"], "DSD_T6");

    let mut book = open_xlsx(&out);
    assert_eq!(book.sheet_names(), sheets.iter().map(|s| s.0.to_owned()).collect::<Vec<_>>());
    // Defined names locate each table.
    let names = book.defined_names().to_vec();
    let t6 = names.iter().find(|(n, _)| n == "DSD_T6").unwrap();
    let absolute: Vec<String> = tables[5]["range"]
        .as_str()
        .unwrap()
        .split(':')
        .map(|a| {
            let letters: String = a.chars().take_while(char::is_ascii_uppercase).collect();
            format!("${letters}${}", &a[letters.len()..])
        })
        .collect();
    assert_eq!(t6.1, format!("'손익계산서'!{}", absolute.join(":")));
    // Typed cells of T6, by the envelope's mapping.
    let (sheet, row, col) = grid_origin(&tables[5]);
    let range = book.worksheet_range(&sheet).unwrap();
    let at = |r: u32, c: u32| range.get_value((row + r - 1, col + c - 1)).cloned();
    assert_eq!(at(1, 1), Some(Data::String("과 목".into())));
    assert_eq!(at(2, 2), Some(Data::Float(-1234.0)));
    assert_eq!(at(3, 2), Some(Data::Float(-500.0)));
    assert_eq!(at(4, 2), Some(Data::Float(0.0)));
    assert_eq!(at(5, 2), Some(Data::String("5,6,32".into())), "a note-number list stays text");
    assert_eq!(at(6, 2), Some(Data::Float(2025.0)));
    assert_eq!(at(7, 2), Some(Data::Float(1234.0)), "a footnoted amount is a number");
    assert_eq!(at(8, 2), Some(Data::Float(0.125)));
    assert_eq!(range.get_value((row, col + 2)), Some(&Data::String("T6".into())), "marker beside the first row");
    let statement = book.worksheet_range("손익계산서").unwrap();
    assert_eq!(statement.get_value((0, 0)), Some(&Data::String("손익계산서".into())));
    assert_eq!(statement.get_value((1, 0)), Some(&Data::String("총괄표".into())));
    // Spans of the fixture's T4 become merged ranges at the mapped origin.
    let (sheet, row, col) = grid_origin(&tables[3]);
    let merges: Vec<((u32, u32), (u32, u32))> =
        book.merge_cells_by_sheet_name(&sheet).unwrap().iter().map(|d| (d.start, d.end)).collect();
    assert!(merges.contains(&((row, col), (row + 1, col))), "ROWSPAN=2: {merges:?}");
    assert!(merges.contains(&((row, col + 1), (row, col + 2))), "COLSPAN=2: {merges:?}");
    // The heading after a line break opened 주석2; the nested table follows its container.
    let note2 = book.worksheet_range("주석2").unwrap();
    assert_eq!(note2.get_value((3, 0)), Some(&Data::String("2. 금융상품".into())));
    let (_, row, col) = grid_origin(&tables[6]);
    assert_eq!(note2.get_value((row, col + 1)), Some(&Data::String("위\n[표]".into())));
    let (sheet, row, col) = grid_origin(&tables[7]);
    assert_eq!(sheet, "주석2");
    assert_eq!(note2.get_value((row, col)), Some(&Data::Float(1000.0)));
    assert_eq!(
        book.worksheet_range("주석1").unwrap().get_value((4, 0)),
        Some(&Data::String("회사는 설립되었습니다.".into()))
    );
    // The index links every sheet.
    let index = book.worksheet_range("총괄표").unwrap();
    assert_eq!(index.get_value((3, 0)), Some(&Data::String("표지".into())));
    assert_eq!(index.get_value((10, 1)), Some(&Data::String("주석".into())));
    assert_eq!(index.get_value((10, 2)), Some(&Data::String("2. 금융상품".into())));
}

#[test]
fn xlsx_output_is_byte_identical_across_runs() {
    let w = Work::new("xlsx-repeat");
    let src = xlsx_variant(&w);
    let (a, b) = (w.path("a.xlsx"), w.path("b.xlsx"));
    let ra = dsd(["xlsx", &s(&src), "-o", &s(&a)]).ok();
    let rb = dsd(["xlsx", &s(&src), "-o", &s(&b)]).ok();
    assert_eq!(std::fs::read(&a).unwrap(), std::fs::read(&b).unwrap());
    assert_eq!(ra["sha256"], rb["sha256"]);
}

#[test]
fn xlsx_guards_its_output() {
    let w = Work::new("xlsx-guard");
    let out = w.path("out.xlsx");
    dsd(["xlsx", &s(&w.src()), "-o", &s(&out)]).ok();
    let first = std::fs::read(&out).unwrap();
    dsd(["xlsx", &s(&w.src()), "-o", &s(&out)]).fails("output_exists");
    dsd(["xlsx", &s(&w.src()), "-o", &s(&out), "--force"]).ok();
    assert_eq!(std::fs::read(&out).unwrap(), first);
    let source = std::fs::read(w.src()).unwrap();
    dsd(["xlsx", &s(&w.src()), "-o", &s(&w.src())]).fails("output_exists");
    let forced = dsd(["xlsx", &s(&w.src()), "-o", &s(&w.src()), "--force"]);
    forced.fails("output_exists");
    assert!(forced.error_text().contains("source .dsd"));
    assert_eq!(std::fs::read(w.src()).unwrap(), source, "the source is never replaced");
    dsd(["xlsx", &s(&w.src()), "-o", "-"]).fails("invalid_argument");
    dsd(["xlsx", &s(&w.path("missing.dsd")), "-o", &s(&w.path("x.xlsx"))]).fails("file_not_found");
    std::fs::write(w.path("bad.dsd"), b"not a zip").unwrap();
    dsd(["xlsx", &s(&w.path("bad.dsd")), "-o", &s(&w.path("y.xlsx"))]).fails("invalid_archive");
    dsd(["xlsx", &s(&w.src())]).fails("invalid_invocation");
    assert!(!w.path("x.xlsx").exists() && !w.path("y.xlsx").exists());
    let leftovers: Vec<_> = std::fs::read_dir(&w.dir)
        .unwrap()
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .filter(|n| std::path::Path::new(n).extension().is_some_and(|e| e.eq_ignore_ascii_case("tmp")))
        .collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");
}

#[test]
fn xlsx_places_a_paragraph_table_after_its_own_note_heading() {
    use calamine::{Data, Reader};
    let w = Work::new("xlsx-slot");
    // A literal [표] before a note heading must not take the table that follows the heading.
    let notes = "<SECTION-2><TITLE>주석</TITLE>\r\n<P>1. 일반사항</P>\r\n<P>[표]&amp;cr;2. 리스\
<TABLE><COLGROUP><COL WIDTH=\"100\"></COL></COLGROUP><TBODY><TR><TD>리스 표</TD></TR></TBODY></TABLE></P>\r\n</SECTION-2>\r\n";
    let src = w.variant("slot.dsd", &replace_once(&w.contents(), "</SECTION-2>", &format!("</SECTION-2>\r\n{notes}")));
    let out = w.path("out.xlsx");
    let r = dsd(["xlsx", &s(&src), "-o", &s(&out)]).ok();
    let last = r["tables"].as_array().unwrap().last().unwrap().clone();
    assert_eq!((last["table"].as_u64(), last["sheet"].as_str()), (Some(5), Some("주석2")));
    let mut book = open_xlsx(&out);
    let note1 = book.worksheet_range("주석1").unwrap();
    assert_eq!(note1.get_value((4, 0)), Some(&Data::String("[표]".into())), "the literal mark stays as text");
}

#[test]
fn xlsx_exports_unverified_content_with_a_warning() {
    use calamine::{Data, Reader};
    let w = Work::new("xlsx-unverified");
    let xml = replace_once(&w.contents(), "<P>1. 일반사항</P>", "<NEWTHING><P>새 요소 글</P></NEWTHING>");
    let src = w.variant("unverified.dsd", &xml);
    let out = w.path("out.xlsx");
    let v = dsd(["xlsx", &s(&src), "-o", &s(&out)]).json();
    assert_eq!(v["ok"], true);
    let codes: Vec<&str> = v["warnings"].as_array().unwrap().iter().map(|w| w["code"].as_str().unwrap()).collect();
    assert_eq!(codes, ["unverified-element"]);
    assert!(v["warnings"][0]["message"].as_str().unwrap().contains("<NEWTHING>"));
    let mut book = open_xlsx(&out);
    let range = book.worksheet_range("재무상태표").unwrap();
    assert!(range.cells().any(|(_, _, d)| d == &Data::String("새 요소 글".into())));
}

/// The public fixture plus a note table whose prior-period total is off by
/// 10, a total nothing explains, and a total with nothing above it.
fn foot_variant(w: &Work) -> std::path::PathBuf {
    let note = "<SECTION-2><TITLE>주 석</TITLE>\r\n<P>(단위: 원)</P>\r\n\
<TABLE BORDER=\"1\"><COLGROUP><COL WIDTH=\"200\"></COL><COL WIDTH=\"150\"></COL><COL WIDTH=\"150\"></COL></COLGROUP>\
<THEAD><TR><TH>구 분</TH><TH>당 기</TH><TH>전 기</TH></TR></THEAD><TBODY>\
<TR><TD>합 계</TD><TD>5</TD><TD>5</TD></TR>\
<TR><TD>예금</TD><TD>100</TD><TD>80</TD></TR>\
<TR><TD>현금</TD><TD>20</TD><TD>10</TD></TR>\
<TR><TD>합 계</TD><TD>120</TD><TD>100</TD></TR>\
<TR><TD>기타</TD><TD>7</TD><TD>7</TD></TR>\
<TR><TD>총 계</TD><TD>1,000</TD><TD>1,000</TD></TR>\
</TBODY></TABLE>\r\n</SECTION-2>\r\n";
    let xml = replace_once(&w.contents(), "</SECTION-2>", &format!("</SECTION-2>\r\n{note}"));
    w.variant("foot.dsd", &xml)
}

#[test]
fn foot_proposes_checks_and_reports_unresolved_and_uncovered_totals() {
    let w = Work::new("foot");
    let src = foot_variant(&w);
    let run = dsd(["foot", &s(&src)]);
    let r = run.ok();
    assert!(run.stderr.is_empty());
    let checks = r["checks"].as_array().unwrap();
    // The fixture's balance sheet: a subtotal over its detail lines.
    let first = &checks[0];
    assert_eq!(
        (first["id"].as_str(), first["rule"].as_str(), first["status"].as_str()),
        (Some("v:T3.R3.C2"), Some("hierarchy"), Some("pass"))
    );
    assert_eq!(first["terms"], json!([{"sign": 1, "table": 3, "rows": [4, 5], "col": 2}]));
    assert_eq!(first["target"]["rowLabel"], "Ⅰ.유동자산");
    // The note: 합계 holds in the current period, so the prior period's
    // difference is a finding, with the table's unit.
    let note = |id: &str| checks.iter().find(|c| c["id"] == id).unwrap_or_else(|| panic!("{id}: {checks:?}"));
    let current = note("v:T5.R5.C2");
    assert_eq!((current["status"].as_str(), current["unit"].as_str()), (Some("pass"), Some("원")));
    let prior = note("v:T5.R5.C3");
    assert_eq!((prior["status"].as_str(), prior["difference"].as_f64()), (Some("fail"), Some(10.0)));
    assert_eq!(prior["terms"], json!([{"sign": 1, "table": 5, "rows": [3, 4], "col": 3}]));
    // 총계 matches nothing: unresolved, with its closest candidate evaluated.
    let unresolved: Vec<(&str, &str)> = r["unresolved"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| (c["id"].as_str().unwrap(), c["status"].as_str().unwrap()))
        .collect();
    assert_eq!(unresolved, [("v:T5.R7.C2", "fail"), ("v:T5.R7.C3", "fail")]);
    // The first 합계 has nothing above it.
    let uncovered: Vec<(u64, u64)> = r["uncovered"]
        .as_array()
        .unwrap()
        .iter()
        .map(|u| (u["row"].as_u64().unwrap(), u["col"].as_u64().unwrap()))
        .collect();
    assert_eq!(uncovered, [(2, 2), (2, 3)]);
    assert_eq!(r["uncovered"][0]["kind"], "vertical");
    let count = |status: &str| checks.iter().filter(|c| c["status"] == status).count();
    assert_eq!(
        r["counts"],
        json!({"pass": count("pass"), "fail": 1, "needsJudgment": 0, "unresolved": 2, "candidates": 0, "uncovered": 2, "noteRefs": 0, "missingNotes": 0, "uncited": 0, "dismissed": 0, "moved": 0, "stale": 0}),
        "a failed check is a finding, not a failed command"
    );
}

#[test]
fn foot_reports_a_missing_file() {
    let w = Work::new("foot-missing");
    dsd(["foot", &s(&w.path("absent.dsd"))]).fails("file_not_found");
}

/// The public fixture plus a statement naming notes 4 and 5, and those
/// notes: one holds both periods, one only the current period, and note 5
/// also has a 당기/전기 pair of movement tables.
fn foot_cross_variant(w: &Work) -> std::path::PathBuf {
    let row =
        |cells: &[&str]| format!("<TR>{}</TR>", cells.iter().map(|c| format!("<TD>{c}</TD>")).collect::<String>());
    let head =
        |cells: &[&str]| format!("<TR>{}</TR>", cells.iter().map(|c| format!("<TH>{c}</TH>")).collect::<String>());
    let table = |cols: usize, header: &[&str], rows: &[&[&str]]| {
        format!(
            "<TABLE BORDER=\"1\"><COLGROUP>{}</COLGROUP><THEAD>{}</THEAD><TBODY>{}</TBODY></TABLE>\r\n",
            "<COL WIDTH=\"100\"></COL>".repeat(cols),
            head(header),
            rows.iter().map(|r| row(r)).collect::<String>()
        )
    };
    let unit = "<P>(단위: 원)</P>\r\n";
    let statement = format!(
        "<TABLE BORDER=\"0\"><COLGROUP><COL WIDTH=\"600\"></COL></COLGROUP><TBODY><TR><TD>재 무 상 태 표</TD></TR></TBODY></TABLE>\r\n{unit}{}",
        table(
            4,
            &["과 목", "주 석", "당 기", "전 기"],
            &[&["현금", "4", "1,000", "900"], &["토지", "5", "300", "260"]]
        )
    );
    let notes = format!(
        "<SECTION-2><TITLE>주 석</TITLE>\r\n<P>4. 현금</P>\r\n{unit}{}<P>5. 토지</P>\r\n<P>(1) 당기</P>\r\n{unit}{}<P>(2) 전기</P>\r\n{unit}{}</SECTION-2>\r\n",
        table(3, &["구 분", "당기말", "전기말"], &[&["보통예금", "1,000", "900"]]),
        table(4, &["구 분", "기초", "취득", "기말"], &[&["토지", "250", "50", "300"]]),
        table(4, &["구 분", "기초", "취득", "기말"], &[&["토지", "200", "40", "240"]]),
    );
    let xml = replace_once(&w.contents(), "</SECTION-2>", &format!("</SECTION-2>\r\n{statement}{notes}"));
    w.variant("foot-cross.dsd", &xml)
}

#[test]
fn foot_matches_statement_lines_with_their_notes_and_openings_with_prior_closings() {
    let w = Work::new("foot-cross");
    let r = dsd(["foot", &s(&foot_cross_variant(&w))]).ok();
    let cross: Vec<(&str, &str, &str)> = r["checks"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["id"].as_str().unwrap().starts_with("x:"))
        .map(|c| (c["id"].as_str().unwrap(), c["rule"].as_str().unwrap(), c["status"].as_str().unwrap()))
        .collect();
    assert_eq!(
        cross,
        [
            // 현금: note 4 holds both periods.
            ("x:T6.R2.C3/T7", "statement-note", "pass"),
            ("x:T6.R2.C4/T7", "statement-note", "pass"),
            // The current 토지 opens at 250; the prior table closes at 240.
            ("x:T8.R2.C2", "prior-closing", "fail"),
        ]
    );
    // 토지: note 5 shows the current amount (300) but not the prior one (260).
    let candidates: Vec<&str> = r["candidates"].as_array().unwrap().iter().map(|c| c["id"].as_str().unwrap()).collect();
    // The prior one is compared with the closest 토지 figure of the 전기 table (240).
    assert_eq!(candidates, ["x:T6.R3.C3/T8", "x:T6.R3.C4/T9"]);
    let prior = &r["candidates"][1];
    assert_eq!((prior["status"].as_str(), prior["difference"].as_f64()), (Some("fail"), Some(20.0)));
    assert_eq!(r["candidates"][0]["terms"], json!([{"sign": 1, "table": 8, "row": 2, "col": 4}]));
    assert_eq!(r["counts"]["candidates"], 2);
    // Each named note, with the cells that show the line.
    assert_eq!(
        r["noteRefs"][1],
        json!({"table": 6, "row": 3, "rowLabel": "토지", "section": "재무상태표", "note": 5, "noteTitle": "5. 토지",
            "status": "partial", "amounts": [{"col": 3, "found": {"table": 8, "row": 2, "col": 4}}, {"col": 4}]})
    );
    assert_eq!(r["noteRefs"][0]["status"], "found");
    assert_eq!(r["uncited"], json!([]));
}

#[test]
fn foot_applies_a_checks_file_and_refuses_an_invalid_one() {
    let w = Work::new("foot-checks");
    let src = foot_variant(&w);
    let checks = w.path("checks.json");
    std::fs::write(
        &checks,
        r#"{"checks": [{"id": "v:T5.R5.C3", "kind": "vertical", "origin": "agent",
            "target": {"table": 5, "row": 5, "col": 3, "rowLabel": "합 계", "colLabel": "전 기"},
            "terms": [{"sign": 1, "table": 5, "rows": [3, 4], "col": 3}],
            "tolerance": {"absolute": 10}, "note": "the prior period is rounded"}],
           "dismiss": [{"id": "v:T5.R5.C2", "target": {"table": 5, "row": 5, "col": 2, "rowLabel": "합 계"},
            "reason": "checked by hand"},
            {"id": "v:T5.R6.C2", "target": {"table": 5, "row": 9, "col": 2, "rowLabel": "기타", "section": "주 석"}, "reason": "old draft"}]}"#,
    )
    .unwrap();
    let r = dsd(["foot", &s(&src), "--checks", &s(&checks)]).ok();
    let replaced = r["checks"].as_array().unwrap().iter().find(|c| c["id"] == "v:T5.R5.C3").unwrap();
    assert_eq!(
        (replaced["origin"].as_str(), replaced["status"].as_str(), replaced["allowed"].as_f64()),
        (Some("agent"), Some("pass"), Some(10.0))
    );
    assert!(r["checks"].as_array().unwrap().iter().all(|c| c["id"] != "v:T5.R5.C2"));
    // The dismissed proposal's target as the document has it now, section included.
    assert_eq!(
        r["dismissed"],
        json!([{"id": "v:T5.R5.C2", "reason": "checked by hand",
            "target": {"table": 5, "row": 5, "col": 2, "rowLabel": "합 계", "colLabel": "당 기", "section": "주 석"}}])
    );
    // The second dismissal names a row the table does not have; in its section 기타 is
    // only at R6, so it moved (without the section, a 기타 in a table nearby makes it ambiguous).
    assert_eq!(r["moved"][0]["entry"], "dismissal");
    assert_eq!((r["moved"][0]["found"]["row"].as_u64(), r["moved"][0]["found"]["col"].as_u64()), (Some(6), Some(2)));
    assert!(r["moved"][0]["there"].get("rowLabel").is_none(), "the stated cell does not exist");
    assert_eq!(
        (r["counts"]["dismissed"].as_u64(), r["counts"]["moved"].as_u64(), r["counts"]["stale"].as_u64()),
        (Some(1), Some(1), Some(0))
    );

    std::fs::write(&checks, r#"{"checks": [{"id": "a", "kind": "vertical", "origin": "auto", "target": {"table": 1, "row": 1, "col": 1}, "terms": [{"sign": 1, "table": 1, "row": 1, "col": 1}], "note": "n"}]}"#).unwrap();
    let run = dsd(["foot", &s(&src), "--checks", &s(&checks)]);
    run.fails("invalid_argument");
    assert!(run.error_text().contains("checks[0] (a): a checks file states agent checks"), "{}", run.error_text());
    dsd(["foot", &s(&src), "--checks", &s(&w.path("absent.json"))]).fails("io_error");
}

#[test]
fn foot_writes_a_workbook_with_a_formula_per_check() {
    use calamine::{Data, Reader};
    let w = Work::new("foot-workbook");
    let src = foot_variant(&w);
    let out = w.path("footing.xlsx");
    let r = dsd(["foot", &s(&src), "-o", &s(&out)]).ok();
    let book = &r["workbook"];
    assert_eq!(book["output"], s(&out));
    assert_eq!(book["bytes"].as_u64(), Some(std::fs::metadata(&out).unwrap().len()));
    // The note table (T5) moved down by its check rows' room; its range says where it is now.
    let t5 = book["tables"].as_array().unwrap().iter().find(|t| t["table"] == 5).unwrap();
    let (sheet, top, left) = grid_origin(t5);
    let mut xlsx = open_xlsx(&out);
    let names = xlsx.sheet_names();
    assert_eq!(names[names.len() - 2..], ["미결", "검증"]);
    // T5's prior-period 합 계 (R5C3) is off by 10: its check row holds the live difference.
    let formulas = xlsx.worksheet_formula(&sheet).unwrap();
    let values = xlsx.worksheet_range(&sheet).unwrap();
    let below = top + 7 + 1; // 7 rows, one blank row, then the check rows
    let f = formulas.get_value((below, left + 2)).unwrap();
    let target = format!("{}{}", char::from(b'A' + u8::try_from(left + 2).unwrap()), top + 5);
    assert!(f.starts_with(&format!("ROUND({target}-(SUM(")), "{f}");
    assert_eq!(values.get_value((below, left + 2)), Some(&Data::Float(10.0)));
    // 미결 lists the unresolved total with a live difference, and the uncovered one.
    let open = xlsx.worksheet_range("미결").unwrap();
    assert_eq!(open.get_value((3, 2)), Some(&Data::String("v:T5.R7.C2".into())));
    assert!(xlsx.worksheet_formula("미결").unwrap().get_value((3, 6)).unwrap().starts_with("ROUND("));
    assert_eq!(open.get_value((5, 3)), Some(&Data::String("합산 대상 없음".into())));
    // 총괄표 counts the checks sheet by formula.
    let index = xlsx.worksheet_formula("총괄표").unwrap();
    assert!(index.used_cells().any(|(_, _, f)| f.starts_with("COUNTIFS('검증'!$A$4:$A$")));
    // The run is byte-identical, and its output is guarded like any other.
    let again = w.path("again.xlsx");
    dsd(["foot", &s(&src), "-o", &s(&again)]).ok();
    assert_eq!(std::fs::read(&out).unwrap(), std::fs::read(&again).unwrap());
    dsd(["foot", &s(&src), "-o", &s(&out)]).fails("output_exists");
    dsd(["foot", &s(&src), "-o", &s(&out), "--force"]).ok();
    dsd(["foot", &s(&src), "-o", "-"]).fails("invalid_argument");
    dsd(["foot", &s(&src), "-o", &s(&src), "--force"]).fails("output_exists");
}

#[test]
fn foot_reports_a_small_difference_in_large_amounts_and_survives_any_table_number() {
    let w = Work::new("foot-large");
    let note = "<SECTION-2><TITLE>주 석</TITLE>\r\n<P>(단위: 원)</P>\r\n\
<TABLE BORDER=\"1\"><COLGROUP><COL WIDTH=\"200\"></COL><COL WIDTH=\"150\"></COL></COLGROUP>\
<THEAD><TR><TH>구 분</TH><TH>당 기</TH></TR></THEAD><TBODY>\
<TR><TD>갑</TD><TD>1,000,000,000,000</TD></TR>\
<TR><TD>을</TD><TD>500</TD></TR>\
<TR><TD>합 계</TD><TD>1,000,000,000,000</TD></TR>\
</TBODY></TABLE>\r\n</SECTION-2>\r\n";
    let xml = replace_once(&w.contents(), "</SECTION-2>", &format!("</SECTION-2>\r\n{note}"));
    let src = w.variant("large.dsd", &xml);
    let checks = w.path("checks.json");
    std::fs::write(
        &checks,
        format!(
            r#"{{"checks": [{{"id": "a:total", "kind": "vertical", "origin": "agent",
                "target": {{"table": 5, "row": 4, "col": 2, "rowLabel": "합 계"}},
                "terms": [{{"sign": 1, "table": 5, "rows": [2, 3], "col": 2}}], "note": "합계 sums its rows"}}],
               "dismiss": [{{"id": "x", "target": {{"table": {}, "row": 1, "col": 1, "rowLabel": "합 계"}}, "reason": "r"}}]}}"#,
            usize::MAX
        ),
    )
    .unwrap();
    let r = dsd(["foot", &s(&src), "--checks", &s(&checks)]).ok();
    let total = r["checks"].as_array().unwrap().iter().find(|c| c["id"] == "a:total").unwrap();
    assert_eq!((total["status"].as_str(), total["difference"].as_f64()), (Some("fail"), Some(-500.0)));
    assert_eq!(r["stale"][0]["id"], "x", "a table number past the document is stale, not a crash");
}

#[test]
fn foot_compares_tables_only_in_units_it_can_read() {
    let w = Work::new("foot-units");
    let table = |unit: &str, figure: &str| {
        format!(
            "<P>(단위: {unit})</P>\r\n<TABLE BORDER=\"1\"><COLGROUP><COL WIDTH=\"200\"></COL><COL WIDTH=\"150\"></COL></COLGROUP>\
<THEAD><TR><TH>구 분</TH><TH>당 기</TH></TR></THEAD><TBODY><TR><TD>가</TD><TD>{figure}</TD></TR></TBODY></TABLE>\r\n"
        )
    };
    let note = format!(
        "<SECTION-2><TITLE>주 석</TITLE>\r\n{}{}{}{}</SECTION-2>\r\n",
        table("미상", "10"),
        table("미상", "10"),
        table("주", "10"),
        table("주", "10")
    );
    let xml = replace_once(&w.contents(), "</SECTION-2>", &format!("</SECTION-2>\r\n{note}"));
    let src = w.variant("units.dsd", &xml);
    let checks = w.path("checks.json");
    let cross = |id: &str, target: usize, source: usize| {
        format!(
            r#"{{"id": "{id}", "kind": "cross", "origin": "agent", "target": {{"table": {target}, "row": 2, "col": 2}},
                "terms": [{{"sign": 1, "table": {source}, "row": 2, "col": 2}}], "note": "the same figure"}}"#
        )
    };
    std::fs::write(&checks, format!(r#"{{"checks": [{}, {}]}}"#, cross("a:unknown", 6, 5), cross("a:shares", 8, 7)))
        .unwrap();
    let r = dsd(["foot", &s(&src), "--checks", &s(&checks)]).ok();
    let status = |id: &str| {
        let c = r["checks"].as_array().unwrap().iter().find(|c| c["id"] == id).unwrap();
        (c["status"].as_str().unwrap().to_owned(), c["reason"].as_str().map(str::to_owned))
    };
    let (unknown, reason) = status("a:unknown");
    assert_eq!(unknown, "needsJudgment", "two captions naming an unreadable unit are not comparable");
    assert!(reason.unwrap().contains("unit"));
    assert_eq!(status("a:shares").0, "pass", "a known non-money unit compares with itself");
}

#[test]
fn foot_reports_an_entry_moved_when_quarter_columns_trade_places() {
    let w = Work::new("foot-quarters");
    let note = |first: &str, second: &str| {
        format!(
            "<SECTION-2><TITLE>주 석</TITLE>\r\n<P>(단위: 원)</P>\r\n\
<TABLE BORDER=\"1\"><COLGROUP><COL WIDTH=\"200\"></COL><COL WIDTH=\"150\"></COL><COL WIDTH=\"150\"></COL></COLGROUP>\
<THEAD><TR><TH>구 분</TH><TH>{first}</TH><TH>{second}</TH></TR></THEAD><TBODY>\
<TR><TD>가</TD><TD>10</TD><TD>20</TD></TR><TR><TD>합 계</TD><TD>10</TD><TD>20</TD></TR>\
</TBODY></TABLE>\r\n</SECTION-2>\r\n"
        )
    };
    let variant = |name: &str, first: &str, second: &str| {
        let xml = replace_once(&w.contents(), "</SECTION-2>", &format!("</SECTION-2>\r\n{}", note(first, second)));
        w.variant(name, &xml)
    };
    let before = variant("before.dsd", "Ⅰ 분기", "Ⅱ 분기");
    let after = variant("after.dsd", "Ⅱ 분기", "Ⅰ 분기");
    let checks = w.path("checks.json");
    std::fs::write(
        &checks,
        r#"{"checks": [{"id": "a:q1", "kind": "vertical", "origin": "agent",
            "target": {"table": 5, "row": 3, "col": 2, "rowLabel": "합 계", "colLabel": "Ⅰ 분기"},
            "terms": [{"sign": 1, "table": 5, "row": 2, "col": 2}], "note": "the quarter's total"}]}"#,
    )
    .unwrap();
    let r = dsd(["foot", &s(&before), "--checks", &s(&checks)]).ok();
    assert!(r["checks"].as_array().unwrap().iter().any(|c| c["id"] == "a:q1"), "applies where its labels are");
    let r = dsd(["foot", &s(&after), "--checks", &s(&checks)]).ok();
    assert!(r["checks"].as_array().unwrap().iter().all(|c| c["id"] != "a:q1"), "not applied to the other quarter");
    assert_eq!(r["moved"][0]["id"], "a:q1");
    assert_eq!(
        (r["moved"][0]["found"]["col"].as_u64(), r["moved"][0]["there"]["colLabel"].as_str()),
        (Some(3), Some("Ⅱ 분기"))
    );
}

#[test]
fn foot_pairs_prior_closings_only_when_each_table_has_one_fit() {
    let w = Work::new("foot-ambiguous");
    let movement = |caption: &str, open: &str, close: &str| {
        format!(
            "<P>{caption}</P>\r\n<P>(단위: 원)</P>\r\n<TABLE BORDER=\"1\"><COLGROUP><COL WIDTH=\"100\"></COL><COL WIDTH=\"100\"></COL><COL WIDTH=\"100\"></COL><COL WIDTH=\"100\"></COL></COLGROUP>\
<THEAD><TR><TH>구 분</TH><TH>기초</TH><TH>증가</TH><TH>기말</TH></TR></THEAD><TBODY><TR><TD>토지</TD><TD>{open}</TD><TD>10</TD><TD>{close}</TD></TR></TBODY></TABLE>\r\n"
        )
    };
    let note = |tables: &[String]| {
        format!("<SECTION-2><TITLE>주 석</TITLE>\r\n<P>유형자산</P>\r\n{}</SECTION-2>\r\n", tables.concat())
    };
    let run = |name: &str, tables: &[String]| {
        let xml = replace_once(&w.contents(), "</SECTION-2>", &format!("</SECTION-2>\r\n{}", note(tables)));
        let r = dsd(["foot", &s(&w.variant(name, &xml))]).ok();
        r["checks"].as_array().unwrap().iter().filter(|c| c["rule"] == "prior-closing").count()
    };
    let current = movement("(1) 당기 취득원가", "100", "110");
    let prior = movement("(2) 전기 취득원가", "90", "100");
    assert_eq!(run("one.dsd", &[current.clone(), prior.clone()]), 1, "one current and one prior table pair");
    assert_eq!(run("two.dsd", &[current.clone(), current, prior]), 0, "the prior table fits two: ambiguous");
}

#[test]
fn foot_needs_judgment_for_figures_beyond_the_compared_places() {
    let w = Work::new("foot-places");
    let note = "<SECTION-2><TITLE>주 석</TITLE>\r\n<P>(단위: 원)</P>\r\n\
<TABLE BORDER=\"1\"><COLGROUP><COL WIDTH=\"200\"></COL><COL WIDTH=\"150\"></COL></COLGROUP>\
<THEAD><TR><TH>구 분</TH><TH>당 기</TH></TR></THEAD><TBODY>\
<TR><TD>가</TD><TD>0</TD></TR><TR><TD>나</TD><TD>0.0000000000000000000000000000001</TD></TR>\
</TBODY></TABLE>\r\n</SECTION-2>\r\n";
    let xml = replace_once(&w.contents(), "</SECTION-2>", &format!("</SECTION-2>\r\n{note}"));
    let src = w.variant("places.dsd", &xml);
    let checks = w.path("checks.json");
    std::fs::write(
        &checks,
        r#"{"checks": [{"id": "a:tiny", "kind": "vertical", "origin": "agent",
            "target": {"table": 5, "row": 3, "col": 2}, "terms": [{"sign": 1, "table": 5, "row": 2, "col": 2}],
            "note": "a 31-place figure against 0"}]}"#,
    )
    .unwrap();
    let r = dsd(["foot", &s(&src), "--checks", &s(&checks)]).ok();
    let c = r["checks"].as_array().unwrap().iter().find(|c| c["id"] == "a:tiny").unwrap();
    assert_eq!(c["status"], "needsJudgment", "not compared at a precision that would hide its digits");
    assert!(c["reason"].as_str().unwrap().contains("31 decimal places"));
}

#[test]
fn compare_report_reaches_a_column_only_a_merged_cell_covers() {
    let w = Work::new("compare-merged-col");
    let xml = w.contents();
    // Widen the shareholder table's last column into two in every row, so the new
    // grid column has no cell of its own.
    let other_xml = xml
        .replacen("<COL WIDTH=\"200\"></COL>\r\n</COLGROUP>", "<COL WIDTH=\"100\"></COL>\r\n<COL WIDTH=\"100\"></COL>\r\n</COLGROUP>", 1)
        .replacen("COLSPAN=\"2\" HEIGHT=\"23\" VALIGN=\"MIDDLE\" WIDTH=\"391\">당기말", "COLSPAN=\"3\" HEIGHT=\"23\" VALIGN=\"MIDDLE\" WIDTH=\"391\">당기말", 1)
        .replacen("<TH ACOPYCOL=\"Y\" ADELETECOL=\"Y\" AMOVECOL=\"N\" HEIGHT=\"23\" VALIGN=\"MIDDLE\" WIDTH=\"191\">지분율(%)", "<TH ACOPYCOL=\"Y\" ADELETECOL=\"Y\" AMOVECOL=\"N\" COLSPAN=\"2\" HEIGHT=\"23\" VALIGN=\"MIDDLE\" WIDTH=\"191\">지분율(%)", 1)
        .replacen("<TD ALIGN=\"RIGHT\" HEIGHT=\"23\" VALIGN=\"MIDDLE\" WIDTH=\"191\">60.00%", "<TD ALIGN=\"RIGHT\" COLSPAN=\"2\" HEIGHT=\"23\" VALIGN=\"MIDDLE\" WIDTH=\"191\">60.00%", 1)
        .replacen("<TD ALIGN=\"RIGHT\" HEIGHT=\"23\" VALIGN=\"MIDDLE\" WIDTH=\"191\">40.00%", "<TD ALIGN=\"RIGHT\" COLSPAN=\"2\" HEIGHT=\"23\" VALIGN=\"MIDDLE\" WIDTH=\"191\">40.00%", 1)
        .replacen(">60,000<", ">61,000<", 1);
    let other = w.variant("other.dsd", &other_xml);
    let r = dsd(["compare", &s(&w.src()), &s(&other)]).ok();
    assert_eq!(r["items"][0]["columns"], json!([{"kind": "onlyOther", "other": 4, "header": "당기말 / 지분율(%)"}]));
    let html = w.path("c.html");
    dsd(["compare", &s(&w.src()), &s(&other), "--format", "html", "-o", &s(&html)]).ok();
    let page = std::fs::read_to_string(&html).unwrap();
    // Every change has a place to step to; the merged cells over the new column
    // carry its number without being marked added.
    let reachable = |page: &str| -> usize {
        let data = &page[page.find("id=\"data\">").unwrap() + "id=\"data\">".len()..];
        let changes: Value = serde_json::from_str(&data[..data.find("</script>").unwrap()]).unwrap();
        let targets: Vec<&str> = page.split(" data-d=\"").skip(1).map(|t| &t[..t.find('"').unwrap()]).collect();
        for n in 0..changes.as_array().unwrap().len() {
            assert!(targets.iter().any(|t| t.split(' ').any(|d| d == n.to_string())), "change {n} has no target");
        }
        changes.as_array().unwrap().iter().position(|c| c["kind"] == "열").unwrap()
    };
    let column = reachable(&page);
    let merged = format!(
        "<td colspan=\"2\" data-d=\"{column}\" style=\"text-align:right;vertical-align:middle;white-space:nowrap;\">60.00%</td>"
    );
    assert!(page.contains(&merged), "{page}");
    assert!(!page.contains("class=\"d added\""), "a cell over a paired column is not marked added");

    // A column only an added row has a cell in: that cell carries it.
    let row = "<TR ACOPY=\"Y\" ADELETE=\"Y\" HEIGHT=\"30\">\r\n<TD HEIGHT=\"23\" VALIGN=\"MIDDLE\" WIDTH=\"191\">";
    let ragged = xml
        .replacen(
            "<COL WIDTH=\"200\"></COL>\r\n</COLGROUP>",
            "<COL WIDTH=\"100\"></COL>\r\n<COL WIDTH=\"100\"></COL>\r\n</COLGROUP>",
            1,
        )
        .replacen(
            &format!("{row}기타</TD>"),
            &format!("{row}신규</TD>\r\n<TD>1</TD>\r\n<TD>2%</TD>\r\n<TD>비고</TD>\r\n</TR>\r\n{row}기타</TD>"),
            1,
        );
    let other = w.variant("ragged.dsd", &ragged);
    let html = w.path("ragged.html");
    dsd(["compare", &s(&w.src()), &s(&other), "--format", "html", "-o", &s(&html)]).ok();
    let page = std::fs::read_to_string(&html).unwrap();
    let column = reachable(&page);
    assert!(page.contains(&format!("<td data-d=\"{column}\">비고</td>")), "{page}");
}
