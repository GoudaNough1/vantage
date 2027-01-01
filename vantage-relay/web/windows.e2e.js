// Runs the real program on Windows against a pretend Azure, and controls it from Chrome like a person would.
// node windows.e2e.js <folder with the built programs>
import assert from 'node:assert/strict';
import { execFileSync, spawn } from 'node:child_process';
import { createHash } from 'node:crypto';
import { existsSync, readFileSync, writeFileSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { chromium } from 'playwright-core';

const SITE = 'http://localhost:8080';
const built = resolve(process.argv[2]);
const home = join(process.env.LOCALAPPDATA, 'Vantage');
const pause = (ms) => new Promise((done) => setTimeout(done, ms));

async function until(what, look) {
	for (let i = 0; i < 120; i++) {
		const found = await look();
		if (found) return console.log(`ok: ${what}`) ?? found;
		await pause(250);
	}
	throw new Error(`never happened: ${what}`);
}

const powershell = (script) => execFileSync('powershell', ['-NoProfile', '-Command', script], { encoding: 'utf8' }).trim();
const WIN32 = `Add-Type -Namespace W -Name U -MemberDefinition '
[DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern IntPtr FindWindow(string c, string t);
[DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern IntPtr FindWindowEx(IntPtr p, IntPtr a, string c, string t);
[DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetWindowText(IntPtr h, System.Text.StringBuilder s, int n);
[DllImport("user32.dll")] public static extern IntPtr PostMessage(IntPtr h, int m, IntPtr w, IntPtr l);
';`;

// What the box Vantage has on the screen says. PowerShell turns a plain $null into an empty title.
const READ_BOX = `${WIN32}
$box = [W.U]::FindWindow('#32770', 'Vantage'); if ($box -eq [IntPtr]::Zero) { exit }
$text = New-Object Text.StringBuilder 500; $label = [IntPtr]::Zero
do {
	$label = [W.U]::FindWindowEx($box, $label, 'Static', [NullString]::Value)
	[void][W.U]::GetWindowText($label, $text, 500)
} while ($label -ne [IntPtr]::Zero -and $text.Length -eq 0)
$text.ToString() -replace '\\s+', ' '`;

const sayYes = () =>
	until('Windows asked a question', () =>
		powershell(`${READ_BOX}
[void][W.U]::PostMessage($box, 0x111, [IntPtr]6, [IntPtr]::Zero)
while ([W.U]::FindWindow('#32770', 'Vantage') -eq $box) { Start-Sleep -Milliseconds 50 }`),
	);

const azure = spawn(join(built, 'examples', 'pretend_azure.exe'), {
	env: { ...process.env, PAGE_DIR: resolve('../page'), PROGRAM: join(built, 'vantage.exe') },
	stdio: 'inherit',
});
const browser = await chromium.launch({ channel: 'chrome' });
try {
	await until('the website is up', () => fetch(`${SITE}/health`).then((answer) => answer.ok, () => false));
	const page = await browser.newPage();
	page.on('pageerror', (error) => console.log('page error:', error.message));
	await page.goto(SITE);
	await page.click('text=Sign in with Microsoft');
	await page.waitForSelector('#add:not([hidden])');

	const download = await page.evaluate(async () => {
		const bytes = new Uint8Array(await (await fetch('/Vantage.exe')).arrayBuffer());
		let text = '';
		for (let at = 0; at < bytes.length; at += 30000) text += String.fromCharCode(...bytes.subarray(at, at + 30000));
		return btoa(text);
	});
	const program = join(process.env.RUNNER_TEMP, 'Vantage (1).exe');
	writeFileSync(program, Buffer.from(download, 'base64'));
	spawn(program, { detached: true, stdio: 'ignore' });

	await until('it installed itself', () => existsSync(join(home, 'this-pc.key')));
	assert.match(
		powershell(`(Get-ItemProperty 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Run').Vantage`),
		/AppData\\Local\\Vantage\\Vantage\.exe"$/,
	);
	const claim = createHash('sha256').update(readFileSync(join(home, 'this-pc.key'))).digest('hex');
	await page.goto('about:blank');
	await page.goto(`${SITE}/#add=${claim}&name=RUNNER`);
	await page.click('#setup-yes');
	await page.waitForSelector('.ready');
	console.log('ok: the PC is on the list and ready');

	await page.click('.open');
	const first = await sayYes();
	assert.match(first, /Chrome on Windows just signed in/);
	await page.waitForSelector('#check-yes:not([hidden])');
	const number = await page.textContent('#number');
	await page.click('#check-yes');
	assert.ok((await sayYes()).includes(number), 'both show the same number');

	await until('the screen shows up', () => page.evaluate(() => document.getElementById('status').hidden));
	await pause(2000);
	const picture = await page.evaluate(() => {
		const screen = document.getElementById('screen');
		const { data } = screen.getContext('2d').getImageData(0, 0, screen.width, screen.height);
		const colors = new Set();
		for (let i = 0; i < data.length; i += 404) colors.add((data[i] << 16) | (data[i + 1] << 8) | data[i + 2]);
		return { width: screen.width, height: screen.height, colors: colors.size };
	});
	console.log('the picture:', picture);
	assert.ok(picture.colors > 3, 'it has something in it');

	const stage = await page.locator('#stage').boundingBox();
	await page.mouse.move(stage.x + stage.width / 2, stage.y + stage.height / 2);
	await until('the mouse went to the middle', () => {
		const where = powershell(`Add-Type -A System.Windows.Forms; $p = [Windows.Forms.Cursor]::Position; "$($p.X) $($p.Y)"`);
		const [x, y] = where.split(' ').map(Number);
		return Math.abs(x - picture.width / 2) < 3 && Math.abs(y - picture.height / 2) < 3;
	});

	await page.click('[data-do="leave"]');
	await page.click('.open');
	await until('it connects again without asking', () =>
		page.evaluate(() => document.getElementById('status').hidden && !document.getElementById('session').hidden),
	);
	await page.click('[data-do="leave"]');

	page.on('dialog', (dialog) => dialog.accept());
	await page.click('summary');
	await page.click('#known li:has-text("RUNNER") button');
	assert.match(
		await until('the PC says it was removed', () => powershell(READ_BOX)),
		/taken off your list/,
	);
	console.log('everything worked');
} catch (error) {
	for (const page of browser.contexts().flatMap((context) => context.pages())) {
		console.log('the page says:', (await page.locator('body').innerText()).replace(/\s+/g, ' '));
	}
	console.log('the box says:', powershell(READ_BOX));
	throw error;
} finally {
	await browser.close();
	azure.kill();
}
process.exit(0);
