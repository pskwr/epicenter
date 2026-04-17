import { invoke } from '@tauri-apps/api/core';
import { readText, writeText } from '@tauri-apps/plugin-clipboard-manager';
import { platform } from '@tauri-apps/plugin-os';
import { tryAsync } from 'wellcrafted/result';
import type { TextService } from './types';
import { TextError } from './types';

// On Linux/Wayland the clipboard-manager plugin (arboard) fails on compositors
// that do not expose wlr-data-control (GNOME Mutter). Route to wl-copy/wl-paste
// via native Tauri commands in that case.
const isLinux = platform() === 'linux';

export function createTextServiceDesktop(): TextService {
	return {
		readFromClipboard: () =>
			tryAsync({
				try: async () => {
					if (isLinux) {
						const text = await invoke<string>('linux_clipboard_read_text');
						return text.length > 0 ? text : null;
					}
					const text = await readText();
					return text ?? null;
				},
				catch: (error) => TextError.ClipboardRead({ cause: error }),
			}),

		copyToClipboard: (text) =>
			tryAsync({
				try: () =>
					isLinux
						? invoke<void>('linux_clipboard_write_text', { text })
						: writeText(text),
				catch: (error) => TextError.ClipboardWrite({ cause: error }),
			}),

		writeToCursor: async (text) =>
			tryAsync({
				try: () => invoke<void>('write_text', { text }),
				catch: (error) => TextError.WriteToCursor({ cause: error }),
			}),

		simulateEnterKeystroke: () =>
			tryAsync({
				try: () => invoke<void>('simulate_enter_keystroke'),
				catch: (error) => TextError.SimulateKeystroke({ cause: error }),
			}),
	};
}
