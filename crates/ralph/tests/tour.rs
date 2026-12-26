use ralph_core::tour::{
    check, BriefNotice, CheckedBundle, Evidence, SourceFile, TestLog, TestOutcome,
};
use serde_json::{json, Value};

fn sample_evidence() -> Evidence {
    Evidence {
        before: concat!("3831ba5b", "abf8063294f3baea1489beadae5a6328").into(),
        after: "8418b831c0b2cb9fa0b1e2a1045ef05eb90755cf".into(),
        files: vec![
            SourceFile {
                path: "crates/ralph/src/chat/pane/run.rs".into(),
                before: Some(
                    concat!(
                        "                    self.pane.hint = None;\n",
                        "separator one\n",
                        "            if self.pane.hint.is_some() {\n"
                    )
                    .into(),
                ),
                after: Some(
                    concat!(
                        "                    Event::AskedInReader(kind)\n",
                        "separator one\n",
                        "            if self.pane.question_was_relayed() {\n"
                    )
                    .into(),
                ),
            },
            SourceFile {
                path: "crates/core/src/chat_pane/machine.rs".into(),
                before: Some(
                    concat!(
                        "        Event::Asked(kind) => {\n",
                        "separator two\n",
                        "separator three\n"
                    )
                    .into(),
                ),
                after: Some(
                    concat!(
                        "        Event::Asked(kind) | Event::AskedInReader(kind) => {\n",
                        "separator two\n",
                        "                    pane.kept.open(None);\n",
                        "                    QuestionLocation::Reader\n",
                        "separator three\n",
                        "                pane.question_location = None;\n"
                    )
                    .into(),
                ),
            },
            SourceFile {
                path: "crates/ralph/tests/serve_connect/prompt_pane.rs".into(),
                before: Some("separator four\n".into()),
                after: Some(
                    concat!(
                        "separator four\n",
                        "        f.read(\"received.log\").contains(\"deny\").then_some(())\n"
                    )
                    .into(),
                ),
            },
        ],
        logs: vec![
            TestLog {
                id: 1,
                name: "escape_keeps_the_permission_hint_without_an_output_pane".into(),
                outcome: TestOutcome::Passed,
            },
            TestLog {
                id: 2,
                name: "unhinted_question_mark_reopens_without_sending_an_answer".into(),
                outcome: TestOutcome::Passed,
            },
        ],
        brief: BriefNotice::Used,
    }
}

fn sample_story() -> Value {
    let run = "crates/ralph/src/chat/pane/run.rs";
    let machine = "crates/core/src/chat_pane/machine.rs";
    json!({
        "setup": {"title":"Escape made a decision disappear", "passage":"You're working without an output pane. A permission question opens over your draft. You press Escape to check what you wrote. The reader closes and the prompt looks idle, although the worker is still waiting. The shell erased the hint as soon as it opened the reader. Why erase it in the first place?", "path":run, "hunk":1, "before":{"first":1,"lines":["                    self.pane.hint = None;\n"]}, "after":{"first":1,"lines":["                    Event::AskedInReader(kind)\n"]}},
        "middle": [
            {"title":"One hint had two jobs", "passage":"Press `?` to read the question again. The shell used the hint to decide whether to forward that key to the output pane. Simply keeping the hint would send a local request out through the answer channel. We need to remember where the question appeared. Who knows that when it arrives?", "path":run, "hunk":2, "before":{"first":3,"lines":["            if self.pane.hint.is_some() {\n"]}, "after":{"first":3,"lines":["            if self.pane.question_was_relayed() {\n"]}},
            {"title":"Tell the pane where to look", "passage":"The shell already knows whether another pane showed the question. It can pass that fact along when it asks the prompt to display it. Both events now reach the same place that sets the pending hint. Only one needs a reader.", "path":machine, "hunk":1, "before":{"first":1,"lines":["        Event::Asked(kind) => {\n"]}, "after":{"first":1,"lines":["        Event::Asked(kind) | Event::AskedInReader(kind) => {\n"]}},
            {"title":"Keep the question within reach", "passage":"For you, the pane opens the reader and remembers that the question lives here. Escape can hide the details while the footer still tells you how to answer. Now `?` can reopen those details locally. When should that reminder go away?", "path":machine, "hunk":2, "before":null, "after":{"first":3,"lines":["                    pane.kept.open(None);\n", "                    QuestionLocation::Reader\n"]}},
            {"title":"The answer ends the wait", "passage":"When an answer arrives, the pane clears the location alongside the hint and closes the reader. The next question starts fresh. There's still a practical test. Can you dismiss the reader, see your choices and actually refuse?", "path":machine, "hunk":3, "before":null, "after":{"first":6,"lines":["                pane.question_location = None;\n"]}}
        ],
        "conclusion": {"card":{"title":"Follow the refusal to the worker", "passage":"Yes. The terminal test failed before the fix and passed afterward. It checks the footer after Escape, types `n` and sees the denial arrive. A separate test shows that `?` sends nothing locally.", "path":"crates/ralph/tests/serve_connect/prompt_pane.rs", "hunk":1, "before":null, "after":{"first":2,"lines":["        f.read(\"received.log\").contains(\"deny\").then_some(())\n"]}}, "now":"The denial reaches the worker.", "tests":[1,2], "gap":"These checks don't establish what happens if the output pane disconnects mid-question.", "risk":"That's the risk I'd check next, because the saved location could go stale."}
    })
}

#[allow(clippy::expect_used, reason = "test helper")]
fn writer_story(mut story: Value) -> Value {
    fn card(value: &mut Value) {
        for side in ["before", "after"] {
            if let Some(span) = value[side].as_object_mut() {
                let first = span["first"].as_u64().expect("first line number");
                let count = span
                    .remove("lines")
                    .expect("quoted lines")
                    .as_array()
                    .expect("lines array")
                    .len() as u64;
                span.insert("last".into(), json!(first + count - 1));
            }
        }
    }
    card(&mut story["setup"]);
    for value in story["middle"].as_array_mut().expect("middle cards") {
        card(value);
    }
    card(&mut story["conclusion"]["card"]);
    story
}

#[test]
fn checked_sample_round_trips() {
    let story = sample_story();
    let checked =
        check(&writer_story(story.clone()).to_string(), &sample_evidence()).expect("sample checks");
    let encoded = checked.encode();
    let decoded = CheckedBundle::decode(&encoded).expect("sample decodes");
    let first: Value = serde_json::from_str(&encoded).expect("encoded JSON");
    let second: Value = serde_json::from_str(&decoded.encode()).expect("reencoded JSON");
    assert_eq!(first["story"], story);
    assert_eq!(first, second);
}

fn play_sample(
    brief: BriefNotice,
    story: Value,
    actions: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    play_with_evidence(brief, story, sample_evidence(), actions)
}

fn play_with_evidence(
    brief: BriefNotice,
    story: Value,
    mut evidence: Evidence,
    actions: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let player = std::path::Path::new("src/chat/tour/player.lua");
    assert!(
        player.is_file(),
        "tour player is missing: {}",
        player.display()
    );
    let dir = tempfile::tempdir()?;
    evidence.brief = brief;
    let bundle = check(&writer_story(story).to_string(), &evidence)?;
    std::fs::copy(player, dir.path().join("player.lua"))?;
    std::fs::write(dir.path().join("bundle.json"), bundle.encode())?;
    let driver = format!(
        r#"
vim.o.laststatus = 0
vim.o.showtabline = 0
vim.o.cmdheight = 0
vim.o.columns = 80
vim.o.lines = 24
vim.cmd('enew')
local buf = vim.api.nvim_get_current_buf()
local exit = nil
local job = vim.fn.jobstart({{vim.v.progpath, '--clean', '-n', '-i', 'NONE', '-u', './player.lua', '--cmd', [[lua _G.tour_bundle=vim.json.decode(table.concat(vim.fn.readfile('bundle.json','b'),'\n'))]]}}, {{term=true, on_exit=function(_, code) exit = code end}})
assert(job > 0, 'child did not start')
local function screen()
  return table.concat(vim.api.nvim_buf_get_lines(buf, 0, -1, false), '\n')
end
local function contains(s)
  return screen():find(s, 1, true) ~= nil
end
local function wait_for(predicate, label)
  assert(vim.wait(5000, predicate, 10), label .. '\n' .. screen())
end
local function see(s)
  wait_for(function() return contains(s) end, 'missing ' .. s)
end
local function key(s)
  vim.fn.chansend(job, s)
end
local notice = 'Quotes checked against git. The explanation was not checked.'
see('Escape made a decision disappear')
see(notice)
{actions}
key('q')
wait_for(function() return exit ~= nil end, 'child did not exit')
assert(exit == 0, 'child exited ' .. tostring(exit))
vim.cmd('qa!')
"#
    );
    std::fs::write(dir.path().join("driver.lua"), driver)?;
    let output = std::process::Command::new("nvim")
        .args(["--clean", "-n", "-i", "NONE", "-l", "driver.lua"])
        .current_dir(dir.path())
        .output()?;
    assert!(
        output.status.success(),
        "driver failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(())
}

#[test]
fn every_card_shows_quote_notice_with_or_without_brief_at_80x24() {
    for (brief, message) in [
        (BriefNotice::Used, ""),
        (
            BriefNotice::Missing,
            "Plan missing. This tour uses the ticket and code.",
        ),
        (
            BriefNotice::Unsafe,
            "Plan skipped because its path was unsafe.",
        ),
        (
            BriefNotice::UsedBeforeLoss,
            "The writer used an earlier plan, now missing or unsafe.",
        ),
    ] {
        let actions = format!(
            r#"
local brief = {message:?}
if brief ~= '' then see(brief) end
key('\027[6~')
see(notice)
for _, title in ipairs({{'One hint had two jobs', 'Tell the pane where to look', 'Keep the question within reach', 'The answer ends the wait', 'Follow the refusal to the worker'}}) do
  key(' ')
  see(title)
  see(notice)
end
"#
        );
        play_sample(brief, sample_story(), &actions).unwrap();
    }
}

#[test]
fn source_line_displays_eight_revision_characters() {
    play_sample(
        BriefNotice::Used,
        sample_story(),
        r#"
see('After 8418b831 ·')
key('\t')
see('Before 3831ba5b ·')
"#,
    )
    .unwrap();
}

#[test]
fn escape_explores_and_replay_stays_local() {
    play_sample(
        BriefNotice::Used,
        sample_story(),
        r#"
key(' ')
see('One hint had two jobs')
key('b')
see('Escape made a decision disappear')
see('After 8418b831')
key('\t')
see('Before 3831ba5b')
see('self.pane.hint = None;')
key('\t')
see('After 8418b831')
see('Event::AskedInReader(kind)')
key(' ')
see('One hint had two jobs')
key('r')
see('Escape made a decision disappear')
key('\027')
wait_for(function() return not contains(notice) and not contains('Escape made a decision disappear') end, 'escape did not hide card')
key(':Tour\r')
see('Escape made a decision disappear')
see(notice)
"#,
    ).unwrap();
}

#[test]
fn hostile_text_stays_literal_on_resize() {
    let mut story = sample_story();
    story["middle"][0]["title"] = json!("A long hostile title with ordinary words and %{danger} literal title followed by a visible suffix");
    play_sample(
        BriefNotice::Used,
        story,
        r#"
key(' ')
see('%{danger} literal title')
local whole = 'A long hostile title with ordinary words and %{danger} literal title followed by a visible suffix'
local function resize(w, h)
  vim.o.columns = w
  vim.o.lines = math.max(vim.o.lines, h + 1)
  vim.cmd('wincmd =')
  vim.cmd('resize ' .. h)
  assert(vim.fn.jobresize(job, w, h) == 1)
  local width, height = vim.api.nvim_win_get_width(0), vim.api.nvim_win_get_height(0)
  assert(width == w and height == h, ('window %dx%d'):format(width, height))
  local pty = vim.api.nvim_get_chan_info(job).pty
  local size = vim.trim(vim.fn.system('stty size < ' .. vim.fn.shellescape(pty)))
  assert(size == h .. ' ' .. w, 'PTY rows and columns: ' .. size)
end
resize(132, 40)
see(whole)
see(notice)
resize(80, 24)
wait_for(function() return not contains(whole) end, 'title did not rewrap')
see(notice)
"#,
    ).unwrap();
}
#[test]
fn inline_story_uses_rust_syntax_and_removed_virtual_lines() {
    play_sample(
        BriefNotice::Used,
        sample_story(),
        r#"
key(' ')
see('One hint had two jobs')
local probe = [[
local marks = vim.api.nvim_buf_get_extmarks(0, -1, 0, -1, {details=true})
local focus = false
for _, mark in ipairs(marks) do
  for _, group in ipairs({mark[4].hl_group or '', mark[4].line_hl_group or ''}) do
    if group ~= '' then
      local hl = vim.api.nvim_get_hl(0, {name=group, link=false})
      focus = focus or (mark[2] == 2 and hl.bg ~= nil and hl.fg == nil and not hl.bold)
    end
  end
end
local result = {syntax=vim.bo.syntax, filetype=vim.bo.filetype, keyword=vim.fn.synIDattr(vim.fn.synID(3,13,1),'name'), marks=marks, focus=focus}
vim.fn.writefile({vim.json.encode(result)}, 'probe.json')
]]
vim.fn.writefile(vim.split(probe, '\n'), 'probe.lua')
key(':luafile probe.lua\r')
wait_for(function() return vim.fn.filereadable('probe.json') == 1 end, 'probe missing')
local result = vim.json.decode(table.concat(vim.fn.readfile('probe.json'), '\n'))
assert(result.syntax == 'rust', 'Rust syntax not enabled')
assert(result.filetype == '', 'filetype must stay empty')
assert(result.keyword:match('^rust'), 'Rust keyword has no Rust syntax group')
local title, passage, removed = false, false, false
for _, mark in ipairs(result.marks) do
  local detail = mark[4]
  if detail.virt_lines then
    local text = vim.json.encode(detail.virt_lines)
    title = title or (mark[2] == 2 and detail.virt_lines_above and text:find('One hint had two jobs', 1, true) ~= nil)
    passage = passage or (mark[2] == 2 and detail.virt_lines_above and text:find('Press', 1, true) ~= nil)
    removed = removed or (mark[2] == 2 and detail.virt_lines_above and text:find('self.pane.hint.is_some', 1, true) ~= nil)
  end
end
assert(title and passage and removed and result.focus, 'missing inline story, removed lines, or background focus')
local text = screen()
local old = text:find('self.pane.hint.is_some', 1, true)
local new = text:find('self.pane.question_was_relayed', 1, true)
assert(old and new and old < new, 'removed line must precede changed source')
assert(not text:find('self.pane.question_was_relayed', new + 1, true), 'added line duplicated')
"#,
    ).unwrap();
}

#[test]
fn escape_twice_resumes_same_card_and_quits_from_exploration() {
    play_sample(
        BriefNotice::Used,
        sample_story(),
        r#"
key(' ')
see('One hint had two jobs')
key('\027')
wait_for(function() return not contains(notice) and not contains('One hint had two jobs') end, 'card did not hide')
assert(contains('Esc return') and contains('q finish'), 'exploration guidance missing')
key('\027')
see('One hint had two jobs')
see(notice)
key('\027')
wait_for(function() return not contains(notice) and not contains('One hint had two jobs') end, 'card did not hide again')
"#,
    ).unwrap();
}

#[test]
fn last_card_names_the_observed_test_results() {
    play_sample(
        BriefNotice::Used,
        sample_story(),
        r#"
for _, title in ipairs({'One hint had two jobs', 'Tell the pane where to look', 'Keep the question within reach', 'The answer ends the wait', 'Follow the refusal to the worker'}) do
  key(' ')
  see(title)
end
assert(contains('escape_keeps_the_permission_hint_without_an_output_pane'), 'first test name missing')
assert(contains('unhinted_question_mark_reopens_without_sending_an_answer'), 'second test name missing')
assert(contains('Passed'), 'test result missing')
assert(not contains('Test logs 1, 2'), 'raw log identifiers shown')
"#,
    ).unwrap();
}

#[test]
fn last_card_reports_unknown_tests_without_passed() {
    let mut story = sample_story();
    story["conclusion"]["tests"] = json!("unknown");
    play_sample(
        BriefNotice::Used,
        story,
        r#"
for _, title in ipairs({'One hint had two jobs', 'Tell the pane where to look', 'Keep the question within reach', 'The answer ends the wait', 'Follow the refusal to the worker'}) do
  key(' ')
  see(title)
end
assert(contains('Tests unknown'), 'unknown result missing')
assert(not contains('Passed'), 'unknown tests marked passed')
"#,
    ).unwrap();
}

#[test]
fn fixed_bar_survives_scrolling_a_long_passage() {
    let mut story = sample_story();
    for field in ["now", "gap", "risk"] {
        story["conclusion"][field] = json!(format!(
            "{}{}",
            "A long passage with many words. ".repeat(18),
            if field == "risk" { "end marker" } else { "" }
        ));
    }
    play_sample(
        BriefNotice::Missing,
        story,
        r#"
local brief = 'Plan missing. This tour uses the ticket and code.'
assert(contains(brief), 'brief missing from first card')
for _, title in ipairs({'One hint had two jobs', 'Tell the pane where to look', 'Keep the question within reach', 'The answer ends the wait', 'Follow the refusal to the worker'}) do
  key(' ')
  see(title)
end
assert(not contains('Test logs 1, 2'), 'raw log identifiers shown')
key(string.rep('\027[6~', 6))
see('end marker')
assert(contains(notice), 'fixed notice disappeared')
assert(contains('crates/ralph/tests/serve_connect/prompt_pane.rs') and contains('8418b831'), 'path or revision disappeared')
assert(contains('Space') and contains('Tab'), 'keys disappeared')
assert(contains('f.read') and contains('received.log'), 'focused source disappeared')
"#,
    ).unwrap();
}

fn play_paged(actions: &str) -> Result<(), Box<dyn std::error::Error>> {
    let mut evidence = sample_evidence();
    let before: Vec<String> = (1..=16).map(|n| format!("removed_{n:02}\n")).collect();
    let after: Vec<String> = (1..=22).map(|n| format!("quote_line_{n:02}\n")).collect();
    evidence.files[0].before = Some(format!(
        "{}separator one\n            if self.pane.hint.is_some() {{\n",
        before.concat()
    ));
    evidence.files[0].after = Some(format!(
        "{}separator one\n            if self.pane.question_was_relayed() {{\n",
        after.concat()
    ));
    let mut story = sample_story();
    story["setup"]["passage"] = json!("A short story about this change.");
    story["setup"]["before"]["lines"] = json!(before);
    story["setup"]["after"]["lines"] = json!(after);
    story["middle"][0]["before"]["first"] = json!(18);
    story["middle"][0]["after"]["first"] = json!(24);
    play_with_evidence(BriefNotice::Used, story, evidence, actions)
}

#[test]
fn long_quotes_leave_at_least_half_the_available_rows_for_story() {
    play_paged(r#"
local rows = vim.split(screen(), '\n')
local notice_row
for n, line in ipairs(rows) do if line:find(notice, 1, true) then notice_row = n break end end
assert(notice_row, 'notice missing')
local first_quote
for n, line in ipairs(rows) do if line:find('quote_line_01', 1, true) then first_quote = n break end end
assert(first_quote and first_quote - 1 >= math.ceil((notice_row - 1) / 2), 'story has less than half the available rows')
see('A short story about this change.')
"#).unwrap();
}

#[test]
fn pages_reach_every_removed_and_quote_line_and_page_up_retraces() {
    play_paged(r#"
local pages, removed, quote = {}, {}, {}
local total
local function trimmed(s) return (s:gsub(' +\n', '\n'):gsub('[ \n]+$', '')) end
while true do
  local snapshot = screen()
  local current, count = snapshot:match('page (%d+)/(%d+)')
  assert(current and count, 'page marker missing')
  current, count = tonumber(current), tonumber(count)
  total = total or count
  assert(count == total and current == #pages + 1, 'incorrect page marker')
  assert(contains('Escape made a decision disappear'), 'title missing')
  pages[#pages + 1] = trimmed(snapshot)
  for n = 1, 16 do if snapshot:find(('removed_%02d'):format(n), 1, true) then removed[n] = true end end
  for n = 1, 22 do if snapshot:find(('quote_line_%02d'):format(n), 1, true) then quote[n] = true end end
  if current == count then break end
  key('\027[6~')
  wait_for(function() return screen():find(('page %d/%d'):format(current + 1, count), 1, true) ~= nil end, 'next page missing')
end
for n = 1, 16 do assert(removed[n], 'missing removed line ' .. n) end
for n = 1, 22 do assert(quote[n], 'missing quote line ' .. n) end
key('\027[6~')
key('\027[5~')
wait_for(function() return trimmed(screen()) == pages[#pages - 1] end, 'last PageDown changed page')
for n = #pages - 2, 1, -1 do
  key('\027[5~')
  wait_for(function() return trimmed(screen()) == pages[n] end, 'PageUp did not retrace page ' .. n)
end
"#).unwrap();
}

#[test]
fn narrow_bar_keeps_notice_location_keys_and_page_visible() {
    play_paged(r#"
vim.o.columns = 44
vim.cmd('wincmd =')
assert(vim.fn.jobresize(job, 44, 24) == 1)
wait_for(function() local s = screen():gsub('%s+', ' '); return not contains(notice) and s:find(notice, 1, true) and s:find('page 1/', 1, true) end, 'resized bar missing')
local s = screen():gsub('%s+', ' ')
for _, text in ipairs({'8418b831', 'crates/ralph/src/chat/pane/run.rs', 'Space', 'Tab', 'q quit'}) do assert(s:find(text, 1, true), 'bar missing ' .. text) end
"#).unwrap();
}

#[test]
fn fitting_card_keeps_story_removed_line_and_code_without_page_marker() {
    play_sample(
        BriefNotice::Used,
        sample_story(),
        r#"
see('Escape made a decision disappear')
see('self.pane.hint = None;')
see('Event::AskedInReader(kind)')
assert(not screen():match('page %d+/%d+'), 'single page has a marker')
"#,
    )
    .unwrap();
}

#[test]
fn very_small_window_still_shows_story_text() {
    play_paged(
        r#"
vim.o.columns = 44
vim.cmd('wincmd =')
vim.cmd('resize 10')
assert(vim.fn.jobresize(job, 44, 10) == 1)
key('\t')
see('3831ba5b')
see('Escape made a decision disappear')
see('A short story about this change.')
"#,
    )
    .unwrap();
}
