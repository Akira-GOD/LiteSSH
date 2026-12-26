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

    class Server(asyncssh.SSHServer):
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
        (root / "known_hosts").write_bytes(
            f"[127.0.0.1]:{port} ".encode() + hostkey.export_public_key()
        )
        cfg = root / "ssh_config"
        cfg.write_text(
            f"UserKnownHostsFile {root}/known_hosts\nStrictHostKeyChecking yes\nIdentitiesOnly yes\n"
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
                page.on("pageerror", lambda exc: errors.append(str(exc)))
                page.set_default_timeout(5000)
                await page.goto(url)
                try:
                    await scenario(page, remote, errors)
                except Exception:
                    print("Page errors:", errors)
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
