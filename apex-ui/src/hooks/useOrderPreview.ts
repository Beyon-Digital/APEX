import { useCallback, useEffect, useRef, useState } from 'react';
import { refreshLiveStatus } from '../lib/liveActions';
import { placeOrder, previewOrder } from '../lib/tauri';
import type { NewOrderRequestDto, OrderPreviewDto } from '../lib/types';
import { useLiveStore } from '../stores/liveStore';

/**
 * `ready` is the only state something can be sent from. Everything after `none` asks for a new
 * preview: the app refused it, the confirmation ran out or was voided, it was already used, the
 * request for it failed, or what it described has changed.
 */
export type PreviewStatus = 'none' | 'ready' | 'refused' | 'expired' | 'disarmed' | 'spent' | 'failed' | 'changed';

/** The backend calls behind a preview: an ordinary order's, unless a caller brings its own. */
export interface PreviewCommands<P extends OrderPreviewDto> {
  preview: (request: NewOrderRequestDto) => Promise<P>;
  send: (request: NewOrderRequestDto, confirmationId: string | null) => Promise<string>;
}

const ORDER: PreviewCommands<OrderPreviewDto> = { preview: previewOrder, send: placeOrder };

interface Held<P> {
  request: NewOrderRequestDto;
  preview: P;
  live: boolean;
  at: number;
}

const message = (err: unknown) => (err instanceof Error ? err.message : typeof err === 'string' ? err : 'The order could not be sent');
const expiry = (held: Held<OrderPreviewDto>) => held.at + held.preview.expires_in_secs * 1000;

/** Preview an order, then send exactly what was previewed, with its confirmation. */
export function useOrderPreview<P extends OrderPreviewDto = OrderPreviewDto>(commands = ORDER as PreviewCommands<P>) {
  // The latest ones given, without a change of identity undoing a preview.
  const backend = useRef(commands);
  backend.current = commands;
  const [held, setHeld] = useState<Held<P> | null>(null);
  const [voided, setVoided] = useState<'disarmed' | 'spent' | 'failed' | 'changed' | null>(null);
  const [busy, setBusy] = useState<'previewing' | 'sending' | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [now, setNow] = useState(() => Date.now());
  const armed = useLiveStore((s) => s.status.armed);
  const generation = useRef(0);
  const sending = useRef(false);

  const confirmation = held?.preview.confirmation_id ?? null;
  const status: PreviewStatus = voided ?? (!held ? 'none'
    : held.live && !confirmation ? 'refused'
      : confirmation && now >= expiry(held) ? 'expired'
        : 'ready');

  // Disarming drops every confirmation, so arming again does not bring this one back.
  useEffect(() => {
    if (confirmation && !armed) setVoided((current) => current ?? 'disarmed');
  }, [armed, confirmation]);

  useEffect(() => {
    if (!confirmation) return;
    const timer = setInterval(() => setNow(Date.now()), 500);
    return () => clearInterval(timer);
  }, [confirmation]);

  const reset = useCallback((reason: 'changed' | null = null) => {
    generation.current += 1;
    setHeld(null);
    setVoided(reason);
    setError(null);
    // A send on its way cannot be taken back: it stays busy until it answers.
    setBusy(sending.current ? 'sending' : null);
  }, []);

  /** Ask what the order would do. Resolves to what was held, or `null` if it failed or was overtaken. */
  const ask = useCallback(async (request: NewOrderRequestDto, live: boolean): Promise<Held<P> | null> => {
    const mine = ++generation.current;
    setHeld(null);
    setVoided(null);
    setError(null);
    setBusy('previewing');
    try {
      const preview = await backend.current.preview(request);
      // The app issued a confirmation, so it is armed; do not judge it against an older reading.
      if (preview.confirmation_id) await refreshLiveStatus();
      if (mine !== generation.current) return null;
      const next = { request, preview, live: live || preview.live, at: Date.now() };
      setNow(next.at);
      setHeld(next);
      setBusy(null);
      return next;
    } catch (err) {
      if (mine !== generation.current) return null;
      setError(message(err));
      setVoided('failed');
      setBusy(null);
      return null;
    }
  }, []);

  /** Send the previewed order. Resolves to its id, or `null` when nothing was accepted. */
  const send = useCallback(async (): Promise<string | null> => {
    if (!held || voided || sending.current || (held.live && !held.preview.confirmation_id)) return null;
    if (held.preview.confirmation_id) {
      // Checked again at the moment of sending, not at the last tick.
      if (Date.now() >= expiry(held)) { setNow(Date.now()); return null; }
      if (!useLiveStore.getState().status.armed) { setVoided('disarmed'); return null; }
    }
    sending.current = true;
    setBusy('sending');
    setError(null);
    try {
      return await backend.current.send(held.request, held.preview.confirmation_id);
    } catch (err) {
      setError(message(err));
      setVoided('spent');
      return null;
    } finally {
      sending.current = false;
      setBusy(null);
    }
  }, [held, voided]);

  return {
    status,
    busy,
    error,
    preview: held?.preview ?? null,
    request: held?.request ?? null,
    secondsLeft: held && confirmation ? Math.max(Math.ceil((expiry(held) - now) / 1000), 0) : null,
    ask,
    send,
    reset,
  };
}

export type OrderPreviewFlow = ReturnType<typeof useOrderPreview<OrderPreviewDto>>;
