<script lang="ts">
	import * as Sidebar from '@epicenter/ui/sidebar';
	import { listen, type UnlistenFn } from '@tauri-apps/api/event';
	import { getCurrentWindow } from '@tauri-apps/api/window';
	import { onDestroy, onMount } from 'svelte';
	import { MediaQuery } from 'svelte/reactivity';
	import { goto } from '$app/navigation';
	import { commandCallbacks } from '$lib/commands';
	import { migrateOldSettings } from '$lib/migration/migrate-settings';
	import { rpc } from '$lib/query';
	import { desktopRpc } from '$lib/query/desktop';
	import { services } from '$lib/services';
	import * as recordingIndicatorWindow from '$routes/recording-indicator/recordingIndicatorWindow.tauri';
	import AppLayout from './_components/AppLayout.svelte';
	import BottomNav from './_components/BottomNav.svelte';
	import VerticalNav from './_components/VerticalNav.svelte';

	// Migrate old monolithic settings blob to per-key stores (one-time, idempotent)
	migrateOldSettings();

	let { children } = $props();

	let sidebarOpen = $state(false);
	let unlistenNavigate: UnlistenFn | null = null;
	let unlistenCliCommand: UnlistenFn | null = null;
	let unlistenClose: UnlistenFn | null = null;

	// Sidebar when wide, bottom bar on narrow viewports (phone, small window).
	const isNarrow = new MediaQuery('(max-width: 767px)');

	$effect(() => {
		const unlisten = services.localShortcutManager.listen();
		return () => unlisten();
	});

	// Log app started event once on mount
	$effect(() => {
		rpc.analytics.logEvent({ type: 'app_started' });
	});

	// Listen for navigation events from other windows
	onMount(async () => {
		if (!window.__TAURI_INTERNALS__) return;
		unlistenNavigate = await listen<{ path: string }>(
			'navigate-main-window',
			(event) => {
				goto(event.payload.path);
			},
		);

		// CLI forwarding: `whispering <command>` emits `cli:command` from the
		// single-instance handler or the cold-start setup hook. Dispatch the
		// command id to the registered callback (same path as hotkeys).
		unlistenCliCommand = await listen<string>('cli:command', (event) => {
			const id = event.payload;
			if (id === 'pushToTalkStart') {
				commandCallbacks.pushToTalk('Pressed');
				return;
			}
			if (id === 'pushToTalkStop') {
				commandCallbacks.pushToTalk('Released');
				return;
			}
			const callback = commandCallbacks[id as keyof typeof commandCallbacks];
			if (callback) callback();
		});

		// Close-to-tray: hide the main window instead of quitting when the user
		// clicks the titlebar X. Tray icon stays available to re-open via
		// "Show Window". Prevents the main window from reappearing every time
		// the user runs a CLI command like `whispering push-to-talk-start`.
		const mainWindow = getCurrentWindow();
		unlistenClose = await mainWindow.onCloseRequested(async (event) => {
			event.preventDefault();
			await mainWindow.hide();
		});

		// Kick off tray initialization so the icon appears immediately on
		// startup (tray service is lazy — first call to setTrayIcon inits it).
		void desktopRpc.tray
			.setTrayIcon({ icon: 'IDLE' })
			.catch(() => undefined);

		// Pre-create the floating pill window hidden so the first hotkey fire
		// doesn't pay webview-creation cost (~200-400ms).
		void recordingIndicatorWindow.warmup();
	});

	onDestroy(() => {
		unlistenNavigate?.();
		unlistenCliCommand?.();
		unlistenClose?.();
	});
</script>

{#if isNarrow.current}
	<div class="flex h-full min-h-svh flex-col">
		<div class="flex-1 pb-14">
			<AppLayout> {@render children()} </AppLayout>
		</div>
		<BottomNav />
	</div>
{:else}
	<Sidebar.Provider bind:open={sidebarOpen}>
		<VerticalNav />
		<Sidebar.Inset>
			<AppLayout> {@render children()} </AppLayout>
		</Sidebar.Inset>
	</Sidebar.Provider>
{/if}
