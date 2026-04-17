import { emit, listen } from '@tauri-apps/api/event';
import { error as logError, info as logInfo } from '@tauri-apps/plugin-log';
import {
	LogicalPosition,
	currentMonitor,
} from '@tauri-apps/api/window';
import { WebviewWindow } from '@tauri-apps/api/webviewWindow';
import { Ok, tryAsync } from 'wellcrafted/result';

const WINDOW_LABEL = 'recording-indicator';
// Window is larger than the pill — GNOME/Mutter enforces a minimum window size
// that squashes small windows into squares. We draw a smaller pill inside a
// larger transparent canvas so the rounded corners render correctly.
const WIDTH = 440;
const HEIGHT = 96;
const BOTTOM_OFFSET = 48;

export type IndicatorState = 'recording' | 'transcribing';
export type IndicatorVisibility = 'hidden' | IndicatorState;

// Track the latest state so retry emits always broadcast the current value
// rather than a stale one (prevents a late 'recording' retry overwriting a
// fresh 'transcribing' when the user stops recording quickly).
let currentState: IndicatorVisibility = 'hidden';

function broadcastCurrentState() {
	void emit('recording-indicator:state', currentState);
}

function setAndBroadcast(next: IndicatorVisibility) {
	currentState = next;
	broadcastCurrentState();
	// Retry to cover the pill-still-mounting race. Each retry re-sends the
	// latest state, so a quick transition won't get clobbered.
	setTimeout(broadcastCurrentState, 50);
	setTimeout(broadcastCurrentState, 200);
}

function isTauri(): boolean {
	return typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;
}

async function ensureWindow(): Promise<WebviewWindow> {
	const existing = await WebviewWindow.getByLabel(WINDOW_LABEL);
	if (existing) {
		logInfo('[indicator] reusing existing webview window');
		return existing;
	}

	logInfo('[indicator] creating new webview window');
	// Under XWayland (forced via GDK_BACKEND=x11 in the launch script) transparent
	// windows render correctly, so the pill gets true rounded corners instead of
	// a visible rectangular frame around the border-radius.
	const w = new WebviewWindow(WINDOW_LABEL, {
		url: '/recording-indicator',
		title: 'Whispering Recording',
		width: WIDTH,
		height: HEIGHT,
		decorations: false,
		transparent: true,
		alwaysOnTop: true,
		skipTaskbar: true,
		resizable: false,
		focus: false,
		visible: false,
		shadow: false,
	});

	w.once('tauri://created', () => {
		logInfo('[indicator] tauri://created fired');
	});
	w.once('tauri://error', (event) => {
		logError(`[indicator] tauri://error: ${JSON.stringify(event.payload)}`);
	});

	return w;
}

async function positionBottomCenter(w: WebviewWindow): Promise<void> {
	const monitor = await currentMonitor();
	if (!monitor) {
		logError('[indicator] currentMonitor() returned null');
		return;
	}
	const scale = monitor.scaleFactor;
	const screenW = monitor.size.width / scale;
	const screenH = monitor.size.height / scale;
	const x = Math.round((screenW - WIDTH) / 2);
	const y = Math.round(screenH - HEIGHT - BOTTOM_OFFSET);
	logInfo(
		`[indicator] positioning at x=${x} y=${y} (monitor ${screenW}x${screenH} scale=${scale})`,
	);
	await w.setPosition(new LogicalPosition(x, y));
}

/**
 * Pre-create the pill window once (in 'hidden' state) so state transitions
 * are pure CSS. We never hide/show the OS window — only emit state changes
 * to the inner pill, which slides in/out via CSS transform. This avoids:
 *   (a) focus being stolen from the target app (no show() call)
 *   (b) GNOME re-shuffling the z-stack of alwaysOnTop windows, which made
 *       the dock flicker on every recording start/stop.
 */
export async function warmup(): Promise<void> {
	if (!isTauri()) return;
	await tryAsync({
		try: async () => {
			const w = await ensureWindow();
			await positionBottomCenter(w);
			await w.show();
			await w.setIgnoreCursorEvents(true);
			// Rebroadcast current state whenever the pill says it's ready.
			// Covers the case where show() fires before onMount finished.
			void listen('recording-indicator:ready', () => {
				logInfo('[indicator] pill ready — rebroadcasting current state');
				broadcastCurrentState();
			});
			logInfo('[indicator] warmup done');
		},
		catch: (err) => {
			logError(`[indicator] warmup error: ${String(err)}`);
			return Ok(undefined);
		},
	});
}

export async function show(state: IndicatorState = 'recording'): Promise<void> {
	if (!isTauri()) return;
	logInfo(`[indicator] show() called with state=${state}`);
	// State broadcast first — a failing window API must not block the UI update.
	setAndBroadcast(state);
	// Best-effort: enable pointer events so the pill's buttons are clickable.
	// Wrapped separately so a permission/ACL failure stays non-fatal.
	try {
		const w = await ensureWindow();
		await w.setIgnoreCursorEvents(false);
	} catch (err) {
		logError(`[indicator] show() setIgnoreCursorEvents error: ${String(err)}`);
	}
}

export async function setState(state: IndicatorState): Promise<void> {
	if (!isTauri()) return;
	logInfo(`[indicator] setState(${state})`);
	await tryAsync({
		try: async () => {
			setAndBroadcast(state);
		},
		catch: (err) => {
			logError(`[indicator] setState() error: ${String(err)}`);
			return Ok(undefined);
		},
	});
}

export async function hide(): Promise<void> {
	if (!isTauri()) return;
	logInfo('[indicator] hide() called');
	// Broadcast 'hidden' first so the pill starts sliding out immediately.
	setAndBroadcast('hidden');
	// Best-effort: restore click-through so the empty window doesn't absorb
	// pointer events from the editor below.
	try {
		const w = await WebviewWindow.getByLabel(WINDOW_LABEL);
		if (w) await w.setIgnoreCursorEvents(true);
	} catch (err) {
		logError(`[indicator] hide() setIgnoreCursorEvents error: ${String(err)}`);
	}
}
