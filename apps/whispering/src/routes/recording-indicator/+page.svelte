<script lang="ts">
	import { onDestroy, onMount } from 'svelte';
	import { emit, listen, type UnlistenFn } from '@tauri-apps/api/event';
	import { getCurrentWebviewWindow } from '@tauri-apps/api/webviewWindow';

	let state = $state<'hidden' | 'recording' | 'transcribing'>('hidden');
	let unlisten: UnlistenFn | null = null;

	let recordingStart = $state<number | null>(null);
	let now = $state(Date.now());
	let tickInterval: number | null = null;

	const elapsedSec = $derived(
		recordingStart ? Math.floor((now - recordingStart) / 1000) : 0,
	);
	const elapsedLabel = $derived.by(() => {
		const s = elapsedSec;
		const m = Math.floor(s / 60);
		const sec = s % 60;
		return `${m}:${sec.toString().padStart(2, '0')}`;
	});

	onMount(async () => {
		if (!window.__TAURI_INTERNALS__) return;

		recordingStart = Date.now();
		tickInterval = window.setInterval(() => (now = Date.now()), 250);

		unlisten = await listen<'hidden' | 'recording' | 'transcribing'>(
			'recording-indicator:state',
			(event) => {
				state = event.payload;
				if (event.payload === 'recording') {
					recordingStart = Date.now();
				}
			},
		);

		// Tell main the listener is attached — main will rebroadcast the
		// latest state so we don't miss events emitted before mount completed.
		await emit('recording-indicator:ready');
	});

	onDestroy(() => {
		unlisten?.();
		if (tickInterval) clearInterval(tickInterval);
	});

	async function cancelRecording() {
		if (!window.__TAURI_INTERNALS__) return;
		// Dispatch cancel through the same CLI channel the main window listens on.
		await emit('cli:command', 'cancelManualRecording');
		await getCurrentWebviewWindow().hide();
	}

	async function stopRecording() {
		if (!window.__TAURI_INTERNALS__) return;
		// Dispatch stop+transcribe through the CLI channel.
		await emit('cli:command', 'stopManualRecording');
	}

	async function startDrag(e: PointerEvent) {
		if (!window.__TAURI_INTERNALS__) return;
		const target = e.target as HTMLElement;
		if (target.closest('.close-btn')) return;
		await getCurrentWebviewWindow().startDragging();
	}
</script>

<div
	class="pill"
	data-state={state}
	onpointerdown={startDrag}
	role="presentation"
>
	{#if state !== 'hidden'}
		<div class="status">
			{#if state === 'recording'}
				<span class="dot"></span>
				<div class="bars" aria-hidden="true">
					{#each Array(22) as _, i}
						<span
							style="animation-delay: {(i * 73) % 900}ms; animation-duration: {700 + ((i * 137) % 400)}ms;"
						></span>
					{/each}
				</div>
				<span class="time">{elapsedLabel}</span>
			{:else}
				<span class="spinner"></span>
				<span class="label">Transcribing</span>
			{/if}
		</div>
		{#if state === 'recording'}
			<button
				class="action-btn stop-btn"
				onclick={stopRecording}
				aria-label="Stop and transcribe"
				title="Stop & transcribe"
			>
				<svg width="12" height="12" viewBox="0 0 24 24" fill="currentColor">
					<rect x="5" y="5" width="14" height="14" rx="2" />
				</svg>
			</button>
		{/if}
		<button
			class="action-btn cancel-btn"
			onclick={cancelRecording}
			aria-label="Cancel recording"
			title="Cancel"
		>
			<svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.5" stroke-linecap="round">
				<path d="M18 6L6 18M6 6l12 12" />
			</svg>
		</button>
	{/if}
</div>

<style>
	:global(html),
	:global(body) {
		background: transparent !important;
		color: #fff;
		margin: 0;
		padding: 0;
		overflow: hidden;
		height: 100%;
		width: 100%;
		color-scheme: dark;
		font-family: system-ui, -apple-system, 'Segoe UI', sans-serif;
		display: flex;
		align-items: center;
		justify-content: center;
	}

	.pill {
		box-sizing: border-box;
		display: flex;
		align-items: center;
		gap: 10px;
		width: 360px;
		height: 52px;
		padding: 0 6px 0 18px;
		background: #18181b;
		color: #fafafa;
		border: 1px solid rgba(255, 255, 255, 0.08);
		border-radius: 999px;
		box-shadow:
			0 1px 2px rgba(0, 0, 0, 0.5),
			0 8px 24px rgba(0, 0, 0, 0.4);
		font-size: 13px;
		font-weight: 500;
		user-select: none;
		-webkit-user-select: none;
		cursor: grab;
		transform: translateY(0);
		opacity: 1;
		transition:
			transform 180ms cubic-bezier(0.22, 1, 0.36, 1),
			opacity 150ms ease;
	}

	.pill[data-state='hidden'] {
		/* Translate fully off-window AND fade out. Opacity must hit 0 by
		   animation end so no half-pill peeks above the screen edge. */
		transform: translateY(300%);
		opacity: 0;
		pointer-events: none;
	}

	.pill:active {
		cursor: grabbing;
	}

	.status {
		flex: 1;
		display: flex;
		align-items: center;
		gap: 10px;
		min-width: 0;
	}

	.dot {
		width: 8px;
		height: 8px;
		border-radius: 50%;
		background: #ef4444;
		box-shadow: 0 0 8px rgba(239, 68, 68, 0.6);
		animation: pulse 1.2s ease-in-out infinite;
		flex-shrink: 0;
	}

	.bars {
		flex: 1;
		min-width: 0;
		display: flex;
		align-items: center;
		justify-content: space-between;
		gap: 2px;
		height: 18px;
	}

	.bars span {
		display: block;
		width: 2.5px;
		height: 100%;
		background: #d4d4d8;
		border-radius: 2px;
		transform-origin: center;
		animation: bar-bounce 0.9s ease-in-out infinite;
	}

	.time {
		font-variant-numeric: tabular-nums;
		font-size: 12px;
		color: #a1a1aa;
		letter-spacing: 0.4px;
		flex-shrink: 0;
	}

	.label {
		color: #e4e4e7;
		letter-spacing: 0.3px;
	}

	.spinner {
		width: 12px;
		height: 12px;
		border: 2px solid rgba(255, 255, 255, 0.12);
		border-top-color: #f59e0b;
		border-radius: 50%;
		animation: spin 0.8s linear infinite;
		flex-shrink: 0;
	}

	.action-btn {
		appearance: none;
		background: transparent;
		border: none;
		color: #a1a1aa;
		width: 32px;
		height: 32px;
		display: inline-flex;
		align-items: center;
		justify-content: center;
		border-radius: 50%;
		cursor: pointer;
		padding: 0;
		transition:
			background 120ms ease,
			color 120ms ease;
		flex-shrink: 0;
	}

	.stop-btn:hover {
		background: rgba(34, 197, 94, 0.18);
		color: #86efac;
	}

	.stop-btn:active {
		background: rgba(34, 197, 94, 0.28);
	}

	.cancel-btn:hover {
		background: rgba(239, 68, 68, 0.18);
		color: #fca5a5;
	}

	.cancel-btn:active {
		background: rgba(239, 68, 68, 0.28);
	}

	@keyframes pulse {
		0%,
		100% {
			opacity: 1;
			transform: scale(1);
		}
		50% {
			opacity: 0.5;
			transform: scale(0.75);
		}
	}

	@keyframes bar-bounce {
		0%,
		100% {
			transform: scaleY(0.35);
			opacity: 0.7;
		}
		50% {
			transform: scaleY(1);
			opacity: 1;
		}
	}

	@keyframes spin {
		to {
			transform: rotate(360deg);
		}
	}
</style>
