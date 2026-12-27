"""Linux desktop integration test using only ephemeral SSH keys and loopback.
Run from repo root after cargo build --bins. Needs asyncssh, playwright and chromium.
"""

import asyncio
import contextlib
import os
import shutil
import subprocess
import tempfile
from pathlib import Path

import asyncssh
from playwright.async_api import async_playwright, expect


async def check_trust(page, known_hosts, hostkey, port, logins, identity, clientkey):
    loc = page.locator
    await expect(loc("#local-shells button").first).to_be_visible()
    pin = hostkey.get_fingerprint("sha256")

    async def direct():
        await loc("#password-open").click()
        await loc("#password-profile").select_option("")
        for name, value in {
            "user": "tester",
            "host": "127.0.0.1",
            "port": str(port),
            "password": "only-for-this-test",
        }.items():
            await loc(f'#password-form [name="{name}"]').fill(value)
        await loc('#password-form [value="connect"]').click()

    async def dismiss():
        await loc(".tab-close").first.click()
        if await loc("#app-prompt").is_visible():
            await loc("#app-prompt-action").click()
        await expect(loc(".tab")).to_have_count(0)

    async def prompt():
        await expect(loc("#ssh-question")).to_be_visible()
        await expect(loc("#ssh-accept")).to_have_text("信任并连接")
        await expect(loc("#ssh-decline")).to_be_focused()
        await expect(loc("#ssh-fingerprint")).to_have_text(pin)
        await expect(loc("#ssh-destination")).to_have_text(f"tester@127.0.0.1:{port}")
        assert "only-for-this-test" not in await loc("#ssh-question").inner_text()

    async with page.expect_response("**/api/password") as first:
        await direct()
    first_id = (await (await first.value).json())["id"]
    await prompt()
    # An old or foreign question must not grant trust.
    response = await page.evaluate(
        """async sid=>(await fetch("/api/session/"+sid+"/answer",{
        method:"POST",headers:{"X-Lite-Token":sessionStorage.getItem("litessh-token"),"Content-Type":"application/json"},
        body:JSON.stringify({id:"stale",accept:true})})).status""",
        first_id,
    )
    assert response == 400
    if folder := os.environ.get("LITESSH_TEST_SCREENSHOTS"):
        await page.screenshot(path=str(Path(folder) / "trust.png"))
    await loc("#ssh-copy").click()
    assert await page.evaluate("navigator.clipboard.readText()") == pin
    await loc("#ssh-decline").click()
    await expect(loc(".tab-open")).to_contain_text("已断开")
    assert not known_hosts.read_bytes() and not logins
    await dismiss()
    await direct()
    await prompt()
    assert not known_hosts.read_bytes() and not logins
    await loc("#ssh-accept").click()
    await expect(loc("#quick")).to_be_enabled(timeout=10000)
    await expect(loc(".tab")).to_have_count(1)
    assert hostkey.export_public_key().split()[1] in known_hosts.read_bytes()
    assert logins
    await expect(loc("#file-list")).to_contain_text("sample.txt", timeout=10000)
    await expect(loc("#stats-list")).to_contain_text("CPU")
    await dismiss()
    await direct()
    await expect(loc("#quick")).to_be_enabled(timeout=10000)
    await expect(loc("#ssh-question")).to_be_hidden()
    await expect(loc("#file-list")).to_contain_text("sample.txt", timeout=10000)
    await expect(loc("#stats-list")).to_contain_text("CPU")
    await dismiss()
    attempts = len(logins)
    wrong = asyncssh.generate_private_key("ecdsa-sha2-nistp256")
    prefix = f"[127.0.0.1]:{port} ".encode()
    keep = b"# unrelated record\nother.example " + wrong.export_public_key()
    original = keep + prefix + wrong.export_public_key()
    known_hosts.write_bytes(original)
    await direct()
    await expect(loc("#ssh-accept")).to_have_text("信任并重新连接")
    await expect(loc("#ssh-previous")).to_have_text(wrong.get_fingerprint("sha256"))
    await expect(loc("#ssh-fingerprint")).to_have_text(pin)
    await expect(loc("#ssh-decline")).to_be_focused()
    await loc("#ssh-decline").click()
    await expect(loc(".tab-open")).to_contain_text("已断开")
    assert known_hosts.read_bytes() == original and attempts == len(logins)
    await dismiss()
    await direct()
    await expect(loc("#ssh-previous")).to_be_visible()
    known_hosts.write_bytes(original + b"# another client\n")
    await loc("#ssh-accept").click()
    await expect(loc(".tab-open")).to_contain_text("已断开")
    assert known_hosts.read_bytes() == original + b"# another client\n"
    assert attempts == len(logins)
    await dismiss()
    known_hosts.write_bytes(original)
    await direct()
    await expect(loc("#ssh-previous")).to_be_visible()
    await loc("#ssh-accept").click()
    await expect(loc("#quick")).to_be_enabled(timeout=10000)
    await expect(loc(".tab")).to_have_count(1)
    assert known_hosts.read_bytes() == keep + prefix + hostkey.export_public_key()
    assert any(f.read_bytes() == original for f in known_hosts.parent.glob("*.bak"))
    assert attempts < len(logins)
    await expect(loc("#file-list")).to_contain_text("sample.txt", timeout=10000)
    await dismiss()
    attempts = len(logins)
    revoked = b"@revoked " + prefix + hostkey.export_public_key()
    known_hosts.write_bytes(revoked)
    await direct()
    await expect(loc(".tab-open")).to_contain_text("已断开")
    await expect(loc("#ssh-question")).to_be_hidden()
    await expect(loc(".current .xterm-rows")).to_contain_text("密钥已撤销")
    assert known_hosts.read_bytes() == revoked and attempts == len(logins)
    await dismiss()
    known_hosts.write_bytes(b"")
    await loc(".profile-main").first.click()
    await prompt()
    await loc("#ssh-accept").click()
    await expect(loc("#quick")).to_be_enabled(timeout=10000)
    assert hostkey.export_public_key().split()[1] in known_hosts.read_bytes()
    await dismiss()
    await asyncio.to_thread(
        clientkey.write_private_key, identity, passphrase="test phrase"
    )
    await loc(".profile-main").first.click()
    await expect(loc("#ssh-input-row")).to_be_visible(timeout=10000)
    await expect(loc("#ssh-message")).to_contain_text("passphrase")
    await loc("#ssh-answer").fill("test phrase")
    await page.keyboard.press("Enter")
    await expect(loc("#quick")).to_be_enabled(timeout=10000)
    await expect(loc("#ssh-answer")).to_have_value("")
    await expect(loc(".current .xterm-rows")).not_to_contain_text("test phrase")
    await dismiss()
    clientkey.write_private_key(identity)
    print(
        "PASS: host fingerprint, cancel, trust and sign in, pinned reconnect, changed key re-pair, concurrent edit blocked, revocation blocked, key login"
    )


async def check_copy(page):
    loc = page.locator
    viewport = loc(".current .viewport")
    await viewport.click(button="right")
    await loc('#terminal-menu [data-action="all"]').click()
    all_output = await page.evaluate("navigator.clipboard.readText()")
    assert "LOCAL-415" in all_output
    await viewport.click()
    await expect(loc("#term-copy")).to_be_disabled()
    async with page.expect_request("**/api/session/*/in") as interrupt:
        await page.keyboard.press("Control+c")
    assert (await interrupt.value).post_data_buffer == b"\x03"
    await viewport.click(button="right")
    await loc('#terminal-menu [data-action="select"]').click()
    for keys in ("Control+c", "Control+Shift+c", "Control+Insert"):
        await page.evaluate("navigator.clipboard.writeText('empty')")
        await page.keyboard.press(keys)
        await page.wait_for_function(
            "async()=> (await navigator.clipboard.readText()).includes('LOCAL-415')"
        )
    await page.evaluate("navigator.clipboard.writeText('empty')")
    await viewport.click(button="right")
    await loc('#terminal-menu [data-action="copy"]').click()
    assert "LOCAL-415" in await page.evaluate("navigator.clipboard.readText()")
    await viewport.click()
    print(
        "PASS: terminal select all, copy all, keyboard, context copy and Ctrl+C interrupt"
    )


async def scenario(page, remote, errors):
    def loc(s):
        return page.locator(s)

    async def snapshot(name):
        if folder := os.environ.get("LITESSH_TEST_SCREENSHOTS"):
            await page.screenshot(path=str(Path(folder) / (name + ".png")))

    await expect(loc("#local-shells button").first).to_be_visible()
    await snapshot("welcome")
    async with page.expect_response("**/api/local") as opened:
        await loc("#launch-local").click()
    sid = (await (await opened.value).json())["id"]
    denied = await page.evaluate(
        """async sid=>{
        const headers={"X-Lite-Token":sessionStorage.getItem("litessh-token"),"Content-Type":"application/json","X-Lite-Session":sid};
        const post=async(path,data)=> (await fetch(path,{headers,method:"POST",body:JSON.stringify(data)})).status;
        return [await post("/api/status",{}),await post("/api/files/list",{path:"."}),
            await post("/api/session/"+sid+"/command",{command:"echo test",save:false})]
    }""",
        sid,
    )
    assert denied == [400, 400, 400]
    await expect(loc("#command-line")).to_be_enabled()
    await expect(loc("#quick")).to_be_disabled()
    await expect(loc("#upload")).to_be_disabled()
    await loc("#command-line").fill("printf 'LOCAL-%s\\n' 415")
    await loc("#command-send").click()
    await expect(loc(".current .xterm-rows")).to_contain_text("LOCAL-415")
    await check_copy(page)
    await page.keyboard.press("Control+Shift+f")
    await loc("#find-query").fill("LOCAL-415")
    await expect(loc("#find-count")).to_contain_text("1 / 1")
    await page.keyboard.press("Escape")
    await expect(loc("#find-bar")).to_be_hidden()
    await expect(loc("#term-copy")).to_be_disabled()
    await page.keyboard.press("Control+Shift+p")
    await loc("#palette-query").fill("左右分屏")
    await page.keyboard.press("Enter")
    await expect(loc("#panes")).to_have_attribute("data-layout", "columns")
    await loc(".profile-main").first.click()
    await expect(loc(".term:visible")).to_have_count(2)
    await expect(loc("#quick")).to_be_enabled(timeout=10000)
    await expect(loc("#file-list")).to_contain_text("sample.txt", timeout=10000)
    await expect(loc("#stats-list")).to_contain_text("CPU")
    await loc("#file-filter").fill("sample")
    await expect(loc("#file-list tbody tr")).to_have_count(1)
    await loc("#command-line").fill("ssh draft")
    await loc(".term").first.locator(".pane-bar span").click()
    await expect(loc("#command-line")).to_have_value("")
    await expect(loc("#quick")).to_be_disabled()
    await loc(".term").nth(1).locator(".pane-bar span").click()
    await expect(loc("#command-line")).to_have_value("ssh draft")
    await expect(loc("#file-filter")).to_have_value("sample")
    await loc("#file-filter").fill("")
    await loc("#command-save").check()
    await loc("#command-line").fill("test")
    await loc("#command-send").click()
    await expect(loc(".current .xterm-rows")).to_contain_text("received: test")
    await expect(loc(".term").first.locator(".xterm-rows")).not_to_contain_text(
        "received: test"
    )
    # Drag across just one SSH output line in a split workspace.
    row = loc(".current .xterm-rows > div").filter(has_text="received: test").first
    rect = await row.bounding_box()
    y = rect["y"] + rect["height"] / 2
    await page.mouse.move(rect["x"] + 1, y)
    await page.mouse.down()
    await page.mouse.move(rect["x"] + 150, y, steps=8)
    await page.mouse.up()
    await expect(loc("#term-copy")).to_be_enabled()
    await page.keyboard.press("Control+c")
    assert (
        await page.evaluate("navigator.clipboard.readText()")
    ).strip() == "received: test"
    await loc("#history-open").click()
    await loc("#history-list").get_by_text("填入").click()
    await expect(loc("#command-line")).to_have_value("test")
    await expect(loc("#command-line")).to_be_focused()
    await loc("#command-line").fill("")
    await snapshot("columns")
    separator = loc(".axis-x")
    await separator.focus()
    await page.keyboard.press("ArrowRight")
    await expect(separator).to_have_attribute("aria-valuenow", "55")
    await loc("#workspace-save").click()
    await loc("#app-prompt-action").click()
    await expect(loc("#note")).to_contain_text("已保存工作区")
    await separator.dblclick()
    await expect(separator).to_have_attribute("aria-valuenow", "50")
    await loc(".current .xterm-helper-textarea").evaluate("""el=>{
        const data = new DataTransfer(); data.setData("text/plain","alpha\\nbeta\\n");
        el.dispatchEvent(new ClipboardEvent("paste",{bubbles:true,cancelable:true,clipboardData:data}));
    }""")
    await expect(loc("#paste-review")).to_be_visible()
    await expect(loc(".current .xterm-rows")).not_to_contain_text("alpha")
    await loc("#paste-preview").fill("reviewed\n")
    await loc("#paste-review button[value=paste]").click()
    await expect(loc(".current .xterm-rows")).to_contain_text("received: reviewed")
    async with page.expect_file_chooser() as chooser:
        await loc("#upload").click()
    await (await chooser.value).set_files(
        [
            {"name": name, "mimeType": "text/plain", "buffer": name.encode()}
            for name in ["first.txt", "second.txt"]
        ]
    )
    await loc("#app-prompt-action").click()
    await loc(".term").first.locator(".pane-bar span").click()
    await expect(loc(".transfer-row.done")).to_have_count(2, timeout=15000)
    assert (remote / "first.txt").read_text() == "first.txt"
    assert (remote / "second.txt").read_text() == "second.txt"
    await loc(".term").nth(1).locator(".pane-bar span").click()
    await loc('[data-panel="overview"]').click()
    async with page.expect_download() as pending:
        await (
            loc("#file-list tr")
            .filter(has_text="sample.txt")
            .get_by_text("下载")
            .click()
        )
    path = await (await pending.value).path()
    assert path.read_bytes() == b"sample"
    await page.keyboard.press("Control+Shift+m")
    await expect(loc(".sidebar")).to_be_hidden()
    await page.keyboard.press("Control+Shift+m")
    await loc("#theme-toggle").click()
    await expect(loc("html")).to_have_attribute("data-theme", "light")
    await loc('[data-layout="rows"].tool').click()
    await expect(loc("#panes")).to_have_attribute("data-layout", "rows")
    await expect(loc("#quick")).to_be_enabled()
    await loc("#term-reopen").click()
    await expect(loc(".tab")).to_have_count(3)
    await expect(loc("#quick")).to_be_enabled()
    await loc('[data-layout="grid"].tool').click()
    await page.keyboard.press("Control+Shift+n")
    await expect(loc(".term:visible")).to_have_count(4)
    await snapshot("grid")
    await page.set_viewport_size({"width": 760, "height": 520})
    await snapshot("compact")
    assert await page.evaluate("document.body.scrollWidth <= innerWidth")
    await loc(".tab-open").first.click(button="right")
    await loc("#tab-menu").get_by_text("关闭右侧标签").click()
    await loc("#app-prompt-cancel").click()
    await expect(loc(".tab")).to_have_count(4)
    await loc(".tab-open").first.click(button="right")
    await loc("#tab-menu").get_by_text("关闭右侧标签").click()
    await loc("#app-prompt-action").click()
    await expect(loc(".tab")).to_have_count(1)
    await expect(loc("#command-line")).to_be_enabled()
    await expect(loc("#upload")).to_be_disabled()
    # Exercise the Windows caption event contract in a narrow viewport.
    await page.add_init_script("""
        window.__litesshNativeWindow = true;
        window.captionEvents = [];
        window.ipc = { postMessage(action) { window.captionEvents.push(action); } };
    """)
    await page.reload(timeout=20000)
    await expect(loc("#window-controls")).to_be_visible()
    await expect(loc("#quit")).to_be_hidden()
    for action in ["min", "max", "close"]:
        await loc("#window-" + action).click()
    assert await page.evaluate("window.captionEvents") == [
        "ready",
        "minimize",
        "maximize",
        "close",
    ]
    assert await page.evaluate(
        'document.querySelector("#window-close").getBoundingClientRect().right <= innerWidth'
    )
    await expect(loc("#workspace-restore")).to_be_visible()
    await expect(loc(".tab")).to_have_count(0)
    await loc("#workspace-restore").click()
    await loc("#app-prompt-cancel").click()
    await expect(loc(".tab")).to_have_count(0)
    await loc("#workspace-restore").click()
    await loc("#app-prompt-action").click()
    await expect(loc("#panes")).to_have_attribute("data-layout", "columns")
    await expect(loc(".term:visible")).to_have_count(2)
    await expect(loc("#quick")).to_be_enabled(timeout=10000)
    await expect(separator).to_have_attribute("aria-valuenow", "55")
    await page.evaluate("void window.__liteRequestWindowClose()")
    await loc("#app-prompt-cancel").click()
    assert "close-confirmed" not in await page.evaluate("window.captionEvents")
    await expect(loc(".current .xterm-rows")).not_to_contain_text("received: reviewed")
    await expect(loc("#command-line")).to_have_value("")
    await expect(loc("html")).to_have_attribute("data-theme", "light")
    await page.keyboard.press("Control+Shift+p")
    await loc("#palette-query").fill("清除已保存")
    await page.keyboard.press("Enter")
    async with page.expect_response("**/api/prefs/ui") as saved:
        await loc("#app-prompt-action").click()
    assert (await saved.value).ok
    await page.reload(timeout=20000)
    await expect(loc("#local-shells button").first).to_be_visible()
    await expect(loc("#workspace-restore")).to_be_hidden()
    await loc("#launch-local").click()
    await loc(".tab-close").first.click()
    await loc("#app-prompt-check").check()
    await page.keyboard.press("Escape")
    await expect(loc(".tab")).to_have_count(1)
    await loc(".tab-close").first.click()
    await expect(loc("#app-prompt-check")).not_to_be_checked()
    await loc("#app-prompt-check").check()
    await loc("#app-prompt-action").click()
    await expect(loc(".tab")).to_have_count(0)
    await page.reload(timeout=20000)
    await loc("#launch-local").click()
    await expect(loc("#command-line")).to_be_enabled()
    await page.evaluate("void window.__liteRequestWindowClose()")
    await expect(loc("#app-prompt")).to_be_visible()
    await expect(loc("#app-prompt-check")).to_be_hidden()
    await loc("#app-prompt-cancel").click()
    await loc(".tab-close").first.click()
    await expect(loc(".tab")).to_have_count(0)
    await loc("#settings-open").click()
    pref = loc('#settings-form [name="confirm_tab_close"]')
    await expect(pref).not_to_be_checked()
    await pref.check()
    await loc('#settings-form [value="save"]').click()
    await loc("#launch-local").click()
    await loc(".tab-close").first.click()
    await expect(loc("#app-prompt-check")).to_be_visible()
    await loc("#app-prompt-action").click()
    await expect(loc(".tab")).to_have_count(0)
    print("PASS: close preference, Escape, persistence, window close, reset")
    assert not errors, errors
    print(
        "PASS: local PTY, SSH, split panes, find, palette, paste, SFTP queue, download, focus, tabs, workspace restore"
    )


async def run(root):
    hostkey = asyncssh.generate_private_key("ssh-ed25519")
    clientkey = asyncssh.generate_private_key("ssh-ed25519")
    identity = root / "identity"
    clientkey.write_private_key(identity)
    identity.chmod(0o600)
    remote = root / "remote"
    remote.mkdir()
    (remote / "sample.txt").write_bytes(b"sample")
    (remote / "readme.md").write_bytes(b"guide")

    logins = []

    class Server(asyncssh.SSHServer):
        def password_auth_supported(self):
            return True

        def validate_password(self, username, password):
            logins.append(username)
            return username == "tester" and password == "only-for-this-test"

        def public_key_auth_supported(self):
            return True

        def validate_public_key(self, username, key):
            return username == "tester" and key == clientkey.convert_to_public()

    async def echo(proc):
        if proc.command:
            proc.stdout.write(
                "HOST demo\nUP 3700\nLOAD 0.15\nMemTotal: 4096000\nMemAvailable: 2444000\nDISK 80000 20000 25%\nCPU 500 400\nCPU 600 474\n"
            )
            proc.exit(0)
            return
        proc.stdout.write("Connected to sandbox\n$ ")
        while True:
            try:
                line = await proc.stdin.readline()
            except asyncssh.TerminalSizeChanged:
                continue
            if not line:
                break
            proc.stdout.write("received: " + line.strip() + "\n$ ")

    async with asyncssh.listen(
        "127.0.0.1",
        0,
        server_factory=Server,
        server_host_keys=[hostkey],
        process_factory=echo,
        sftp_factory=lambda ch: asyncssh.SFTPServer(ch, chroot=str(remote)),
    ) as ssh:
        port = ssh.get_port()
        known_hosts = root / ".ssh" / "known_hosts"
        known_hosts.parent.mkdir()
        known_hosts.write_bytes(b"")
        cfg = root / "ssh_config"
        cfg.write_text(
            f"UserKnownHostsFile {known_hosts}\nStrictHostKeyChecking ask\nIdentitiesOnly yes\n"
        )
        env = dict(
            os.environ,
            HOME=str(root),
            LITESSH_HOME=str(root / "profiles"),
            LITESSH_SSH_CONFIG=str(cfg),
        )
        env.pop("SSH_AUTH_SOCK", None)
        await asyncio.to_thread(
            subprocess.run,
            [
                "target/debug/litessh",
                "add",
                "sandbox",
                "tester@127.0.0.1",
                "-p",
                str(port),
                "-i",
                str(identity),
            ],
            check=True,
            env=env,
        )
        app = await asyncio.create_subprocess_exec(
            "target/debug/litessh-desktop",
            "--no-browser",
            env=env,
            stdout=asyncio.subprocess.PIPE,
        )
        try:
            url = (await app.stdout.readline()).decode().strip()
            async with async_playwright() as pw:
                browser = await pw.chromium.launch(
                    executable_path=os.environ.get("CHROMIUM")
                    or shutil.which("chromium")
                )
                page = await browser.new_page(viewport={"width": 1240, "height": 820})
                errors = []
                pending = set()
                page.on("request", lambda req: pending.add(req))
                page.on("requestfinished", lambda req: pending.discard(req))
                page.on("requestfailed", lambda req: pending.discard(req))
                page.on("pageerror", lambda exc: errors.append(str(exc)))
                page.set_default_timeout(5000)
                await page.context.grant_permissions(
                    ["clipboard-read", "clipboard-write"]
                )
                await page.goto(url)
                try:
                    await check_trust(
                        page, known_hosts, hostkey, port, logins, identity, clientkey
                    )
                    await scenario(page, remote, errors)
                except Exception:
                    print("Page errors:", errors)
                    print(
                        "Pending resources",
                        [
                            r.url.split("/")[-1].split("#")[0]
                            for r in pending
                            if r.resource_type in {"script", "stylesheet"}
                        ],
                    )
                    print((await page.locator("body").inner_text())[:900])
                    if folder := os.environ.get("LITESSH_TEST_SCREENSHOTS"):
                        await page.screenshot(path=str(Path(folder) / "failure.png"))
                    raise
                finally:
                    await browser.close()
        finally:
            with contextlib.suppress(ProcessLookupError):
                app.terminate()
            await app.wait()


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as directory:
        asyncio.run(run(Path(directory)))
