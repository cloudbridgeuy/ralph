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
        "title": "Keep permission questions within reach",
        "description": "Reopen a pending question after Escape without losing your draft.",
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
    evidence: Evidence,
    actions: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    play_with_setup(brief, story, evidence, "", actions)
}

fn play_with_setup(
    brief: BriefNotice,
    story: Value,
    mut evidence: Evidence,
    setup: &str,
    actions: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let player = std::path::Path::new("src/chat/tour/player.lua");
    assert!(
        player.is_file(),
        "tour player is missing: {}",
        player.display()
    );
    let dir = tempfile::tempdir()?;
    let run = dir.path().join("run");
    std::fs::create_dir(&run)?;
    evidence.brief = brief;
    let bundle = check(&writer_story(story).to_string(), &evidence)?;
    std::fs::copy(player, run.join("player.lua"))?;
    std::fs::write(run.join("bundle.json"), bundle.encode())?;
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
local unsaved = false
{setup}
local job = vim.fn.jobstart({{vim.v.progpath, '--clean', '-n', '-i', 'NONE', '--cmd', [[lua local original=vim.fn.stdpath; vim.fn.stdpath=function(kind) if kind == 'data' then return vim.fn.getcwd() .. '/../isolated-data' end return original(kind) end]], '-u', './player.lua', '--cmd', 'lua _G.tour_unsaved=' .. tostring(unsaved), '--cmd', [[lua _G.tour_bundle=vim.json.decode(table.concat(vim.fn.readfile('bundle.json','b'),'\n'))]]}}, {{term=true, on_exit=function(_, code) exit = code end}})
assert(job > 0, 'child did not start')
local function screen()
  return table.concat(vim.api.nvim_buf_get_lines(buf, 0, -1, false), '\n')
end
local function contains(s, snapshot)
  return (snapshot or screen()):find(s, 1, true) ~= nil
end
local function wait_for(predicate, label, limit)
  assert(vim.wait(limit or 5000, predicate, 10), (type(label) == 'function' and label() or label) .. '\n' .. screen())
end
local function settled(expected, label)
  local last, changed
  wait_for(function()
    local current, now = screen(), vim.uv.hrtime()
    if current ~= last then last, changed = current, now end
    return current:find(expected, 1, true) ~= nil and now - changed >= 100000000
  end, label or ('missing ' .. expected))
  return last
end
local function read_json(path, label, limit)
  local value, reason = nil, 'missing'
  wait_for(function()
    if vim.fn.filereadable(path) ~= 1 then reason = 'missing'; return false end
    local read, lines = pcall(vim.fn.readfile, path)
    if not read then reason = 'missing'; return false end
    local decoded, result = pcall(vim.json.decode, table.concat(lines, '\n'))
    if not decoded then reason = 'undecodable'; return false end
    value = result
    return true
  end, function() return label .. ': ' .. reason end, limit)
  return value
end
local function see(s)
  wait_for(function() return contains(s) end, 'missing ' .. s)
end
local function key(s)
  vim.fn.chansend(job, s)
end
local notice = 'Code matches git. The story is AI-written and may be wrong.'
see('Escape made a decision disappear')
see(notice)
{actions}
key('q')
wait_for(function() return exit ~= nil end, 'child did not exit')
assert(exit == 0, 'child exited ' .. tostring(exit))
vim.cmd('qa!')
"#
    );
    std::fs::write(run.join("driver.lua"), driver)?;
    let output = std::process::Command::new("nvim")
        .args(["--clean", "-n", "-i", "NONE", "-l", "driver.lua"])
        .current_dir(&run)
        .output()?;
    assert!(
        output.status.success(),
        "driver failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    print!("{}", String::from_utf8_lossy(&output.stdout));
    Ok(())
}

#[test]
fn every_card_shows_quote_notice_with_or_without_brief_at_80x24() {
    for (brief, message) in [
        (BriefNotice::Used, ""),
        (
            BriefNotice::Missing,
            "No plan file was found, so the story uses the ticket and code.",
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
see('New version · line 1 · snapshot 8418b831')
key('\t')
see('Old version · line 1 · snapshot 3831ba5b')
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
see('New version · line 1 · snapshot 8418b831')
key('\t')
see('Old version · line 1 · snapshot 3831ba5b')
see('self.pane.hint = None;')
key('\t')
see('New version · line 1 · snapshot 8418b831')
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
wait_for(function() return not contains(whole) end, 'title did not wrap at 90 columns')
local function title_preserved()
  local rows = vim.split(screen(), '\n')
  for i, row in ipairs(rows) do rows[i] = row:match('^(.+)│') or row end
  local text = table.concat(rows, ' '):gsub('│ ', ''):gsub('%s+', ' ')
  return text:find(whole, 1, true) ~= nil
end
wait_for(title_preserved, 'wrapped title lost text')
see('literal title followed by a')
see(notice)
resize(80, 24)
wait_for(function() return not contains('literal title followed by a') end, 'title did not rewrap')
wait_for(title_preserved, 'narrow title lost text')
see('followed by a visible suffix')
see(notice)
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
local snapshot = settled('Esc return')
assert(contains('Esc return', snapshot) and contains('q finish', snapshot), 'exploration guidance missing')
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
local snapshot = settled('Follow the refusal to the worker')
assert(contains('escape_keeps_the_permission_hint_without_an_output_pane', snapshot), 'first test name missing')
assert(contains('unhinted_question_mark_reopens_without_sending_an_answer', snapshot), 'second test name missing')
assert(contains('Passed', snapshot), 'test result missing')
assert(not contains('Test logs 1, 2', snapshot), 'raw log identifiers shown')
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
local snapshot = settled('Follow the refusal to the worker')
assert(contains('Tests unknown', snapshot), 'unknown result missing')
assert(not contains('Passed', snapshot), 'unknown tests marked passed')
"#,
    ).unwrap();
}

#[test]
fn json_probe_waits_for_complete_content() {
    play_sample(
        BriefNotice::Used,
        sample_story(),
        r#"
vim.fn.writefile({}, 'delayed.json')
vim.schedule(function() vim.fn.writefile({vim.json.encode({answer=42})}, 'delayed.json') end)
local value = read_json('delayed.json', 'probe missing')
assert(value.answer == 42, 'probe content incomplete')
vim.fn.writefile({'{"answer":'}, 'incomplete.json')
local ok, err = pcall(read_json, 'incomplete.json', 'incomplete probe', 30)
assert(not ok and err:find('incomplete probe', 1, true) and err:find('undecodable', 1, true), 'incomplete reason missing')
local missing, message = pcall(read_json, 'missing.json', 'missing probe', 30)
assert(not missing and message:find('missing probe: missing', 1, true), 'missing reason missing')
"#,
    )
    .unwrap();
}

#[test]
fn screen_waits_for_scheduled_page_marker() {
    play_sample(BriefNotice::Used, sample_story(), r#"
local original = buf
vim.cmd('enew')
buf = vim.api.nvim_get_current_buf()
local child = vim.fn.jobstart({'/bin/sh', '-c', [[printf '%s\n' "$1"; read -r line; printf 'page 1/2\n']], 'sh', notice}, {term=true})
assert(child > 0, 'child did not start')
see(notice)
vim.schedule(function() vim.fn.chansend(child, '\r') end)
local snapshot = settled(notice)
assert(snapshot:find('page 1/2', 1, true), 'page marker missing\n' .. snapshot)
buf = original
"#).unwrap();
}

#[path = "tour/context.rs"]
mod context;
#[path = "tour/markdown.rs"]
mod markdown;
#[path = "tour/paging.rs"]
mod paging;
#[path = "tour/syntax.rs"]
mod syntax;

#[test]
fn changed_files_sidebar_groups_truncates_and_survives_resize() {
    let mut evidence = sample_evidence();
    for path in [
        "first/very-long-identical-folder-tail/src/config/check.rs",
        "second/very-long-identical-folder-tail/src/config/check.rs",
        "unicode/src/config/非常に長いファイル名非常に長いファイル名.rs",
    ] {
        evidence.files.push(SourceFile {
            path: path.into(),
            before: Some("old\n".into()),
            after: Some("new\n".into()),
        });
    }
    play_with_evidence(BriefNotice::Used, sample_story(), evidence, r#"
local function resize(w)
  vim.o.columns = w
  vim.o.lines = math.max(vim.o.lines, 25)
  vim.cmd('wincmd =')
  vim.cmd('resize 24')
  assert(vim.fn.jobresize(job, w, 24) == 1)
end
for _, width in ipairs({112, 113, 112, 113}) do
  resize(width)
  local s = settled(width == 113 and 'Changed files' or notice)
  if width == 112 then
    assert(not contains('Changed files', s), 'sidebar visible at 112 columns\n' .. s)
  else
    assert(contains('Changed files · 6', s), 'sidebar count missing\n' .. s)
    local folders, files = {}, {}
    for row in s:gmatch('[^\n]+') do
      local sidebar = row:match('^.+│(.*)$')
      if sidebar and sidebar:find('', 1, true) then folders[#folders+1] = sidebar end
      if sidebar and sidebar:find('', 1, true) then files[#files+1] = sidebar end
      if sidebar and (sidebar:find('', 1, true) or sidebar:find('', 1, true)) then
        assert(vim.fn.strdisplaywidth(sidebar) <= 26, 'sidebar row too wide: ' .. sidebar)
      end
    end
    assert(#folders == 6, 'folder rows missing\n' .. s)
    local first, second = vim.trim(folders[4]), vim.trim(folders[5])
    assert(first ~= second and first:find('src/config/', 1, true) and second:find('src/config/', 1, true) and first:find('…', 1, true) and second:find('…', 1, true), 'folder paths indistinguishable\n' .. s)
    assert(#files == 6 and vim.trim(files[6]):find('…', 1, true) and vim.trim(files[6]):match('%.rs$'), 'file rows or extension missing\n' .. s)
    assert(contains('Event::AskedInReader(kind)', s), 'code focus missing\n' .. s)
  end
end
"#).unwrap();
}

#[test]
fn changed_files_sidebar_scrolls_to_selected_file() {
    let mut evidence = sample_evidence();
    for n in (1..=30).rev() {
        evidence.files.insert(
            0,
            SourceFile {
                path: format!("extra/folder_{n:02}/file_{n:02}.rs"),
                before: Some("old\n".into()),
                after: Some("new\n".into()),
            },
        );
    }
    play_with_evidence(
        BriefNotice::Used,
        sample_story(),
        evidence,
        r#"
vim.o.columns = 113
vim.o.lines = math.max(vim.o.lines, 25)
vim.cmd('wincmd =')
vim.cmd('resize 24')
assert(vim.fn.jobresize(job, 113, 24) == 1)
local s = settled(notice)
local rows = vim.split(s, '\n')
local selected
for n, row in ipairs(rows) do
  if row:find('›', 1, true) and row:find('run.rs', 1, true) then selected = n end
end
assert(selected and selected <= #rows - 4, 'selected file hidden by footer\n' .. s)
assert(contains('Event::AskedInReader(kind)', s), 'code focus missing\n' .. s)
"#,
    )
    .unwrap();
}

#[test]
fn disk_failure_keeps_the_warning_on_every_page() -> Result<(), Box<dyn std::error::Error>> {
    let mut story = sample_story();
    story["setup"]["passage"] = json!("one line\n".repeat(32));
    play_with_setup(
        BriefNotice::Missing,
        story,
        sample_evidence(),
        "unsaved = true",
        r#"
local warning = 'Read-only · Quitting may lose the only copy'
local function warned(marker)
  local snapshot = settled(marker)
  assert(contains(warning, snapshot), 'missing warning on ' .. marker .. '\n' .. snapshot)
end
warned('Card page 1 of')
key('\027[6~')
warned('Card page 2 of')
key('\027')
warned('Esc return')
vim.o.columns = 120
vim.o.lines = 45
vim.cmd('wincmd =')
vim.cmd('resize 44')
assert(vim.fn.jobresize(job, 120, 44) == 1)
warned('Esc return')
key('\027')
warned(notice)
key('r')
warned('Escape made a decision disappear')
"#,
    )
}

#[test]
fn tour_summary_precedes_the_first_card_at_both_sizes() -> Result<(), Box<dyn std::error::Error>> {
    for (w, h) in [(80, 24), (120, 44)] {
        let setup = format!("local w, h = {w}, {h}");
        play_with_setup(
            BriefNotice::Used,
            sample_story(),
            sample_evidence(),
            &setup,
            r#"
vim.o.columns, vim.o.lines = w, h+1
vim.cmd('wincmd =')
vim.cmd('resize ' .. h)
assert(vim.fn.jobresize(job,w,h)==1)
local pty = vim.api.nvim_get_chan_info(job).pty
assert(vim.trim(vim.fn.system('stty size < ' .. vim.fn.shellescape(pty))) == h .. ' ' .. w)
local first = settled(w==120 and 'Changed files' or notice)
local title = 'Keep permission questions within reach'
local name = 'player' .. w
local summary = first:find(title,1,true)
local description = first:find('Reopen a pending question after Escape',1,true)
local card = first:find('Escape made a decision disappear',1,true)
assert(summary and description and summary < description and description < card)
assert(contains('Event::AskedInReader(kind)',first))
io.stdout:write('SCREEN ' .. name .. '\n' .. first .. '\nEND SCREEN\n')
key(' ')
assert(not contains(title, settled('One hint had two jobs')))
"#,
        )?;
    }
    Ok(())
}

#[test]
fn tour_summary_disappears_on_the_second_page() -> Result<(), Box<dyn std::error::Error>> {
    let mut story = sample_story();
    story["setup"]["passage"] = json!("Read the pending question.\n".repeat(21));
    play_sample(
        BriefNotice::Used,
        story,
        r#"
local title = 'Keep permission questions within reach'
assert(contains(title,settled('Card page 1 of ')))
key('\027[6~')
local second = settled('Card page 2 of ')
assert(not contains(title,second) and not contains('Reopen a pending question',second))
assert(contains('Escape made a decision disappear',second))
"#,
    )
}

#[test]
fn first_page_keeps_description_markup_literal() -> Result<(), Box<dyn std::error::Error>> {
    let mut story = sample_story();
    story["description"] = json!("- Show `code`, **bold** and [a link](path)");
    play_sample(
        BriefNotice::Used,
        story,
        r#"
local s = settled(notice)
assert(contains("- Show `code`, **bold** and [a link](path)", s), s)
"#,
    )
}
