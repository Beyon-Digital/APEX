import React, { useEffect, useId, useRef, useState } from 'react';
import {
  buildRule, CONDITIONS, draftErrors, EMPTY_DRAFT, needsSymbol, needsValue, preview, valueLabel, WINDOWS,
  type AlertDraft, type Condition, type DraftErrors,
} from '../../lib/alerts';
import { formatPrice } from '../../lib/format';
import { quoteAge } from '../../lib/quoteAge';
import { addAlert } from '../../lib/tauri';
import { useMarketStore } from '../../stores/marketStore';
import { Modal } from '../app/Modal';
import { SymbolField } from '../common/SymbolField';
import { Button } from '../ui/button';
import { fieldVariants } from '../ui/fieldStyles';
import { Input } from '../ui/input';
import { Select } from '../ui/select';

const Field: React.FC<{ id: string; label: string; help?: React.ReactNode; error?: string; children: React.ReactNode }> = ({ id, label, help, error, children }) => (
  <div>
    <label htmlFor={id} className="text-sm font-medium text-text">{label}</label>
    <div className="mt-1">{children}</div>
    {error ? <p id={`${id}-note`} className="mt-1 text-sm text-danger">{error}</p> : help ? <p id={`${id}-note`} className="mt-1 text-xs text-text-3">{help}</p> : null}
  </div>
);

/** What the last quote says about a price condition, so a level already passed is not a surprise. */
function useLastPrice(draft: AlertDraft): string | null {
  const symbol = draft.symbol.trim().toUpperCase();
  const quote = useMarketStore((s) => s.quotes.get(symbol));
  if (!needsSymbol(draft.condition) || !quote || !(quote.last > 0)) return null;
  const age = quoteAge(quote.updated_at);
  const level = Number(draft.value.trim() || NaN);
  const passed = (draft.condition === 'price_above' && level > 0 && quote.last > level) || (draft.condition === 'price_below' && level > 0 && quote.last < level);
  const last = `Last ${formatPrice(quote.last, symbol)}${age.stale ? ` (${age.label})` : ''}.`;
  return passed ? `${last} It is already ${draft.condition === 'price_above' ? 'above' : 'below'} this, so it fires on the next quote.` : last;
}

/** Make an alert rule. Alerts only tell you something; nothing here can place an order. */
export const AlertForm: React.FC<{ onClose: () => void; onCreated: () => void }> = ({ onClose, onCreated }) => {
  const [draft, setDraft] = useState<AlertDraft>(EMPTY_DRAFT);
  const [tried, setTried] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const form = useRef<HTMLFormElement>(null);
  const id = useId();
  const [goTo, setGoTo] = useState<keyof DraftErrors | null>(null);
  // After the messages are drawn, so that the field knows it is wrong as it takes focus.
  useEffect(() => {
    if (!goTo) return;
    setGoTo(null);
    form.current?.querySelector<HTMLElement>(`[data-field="${goTo}"] input`)?.focus();
  }, [goTo]);
  const errors: DraftErrors = tried ? draftErrors(draft) : {};
  const last = useLastPrice(draft);
  const will = preview(draft);
  const set = <K extends keyof AlertDraft>(key: K, value: AlertDraft[K]) => { setDraft((d) => ({ ...d, [key]: value })); setError(null); };

  const invalid = (key: keyof DraftErrors) => ({ 'aria-invalid': Boolean(errors[key]), 'aria-describedby': errors[key] ? `${id}-${key}-note` : undefined });

  const submit = async (event: React.FormEvent) => {
    event.preventDefault();
    if (busy) return;
    setTried(true);
    const wrong = draftErrors(draft);
    const first = (['symbol', 'value', 'keyword'] as const).find((key) => wrong[key]);
    if (first) {
      setGoTo(first);
      return;
    }
    setBusy(true);
    try {
      await addAlert(`alert_${Date.now()}`, JSON.stringify(buildRule(draft)));
      onCreated();
      onClose();
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  };

  const condition = draft.condition;
  return (
    <Modal title="New alert" onClose={onClose} testId="alert-form">
      <form ref={form} onSubmit={(event) => void submit(event)} noValidate className="flex flex-col gap-4">
        <Field id={`${id}-condition`} label="Condition">
          <Select data-autofocus id={`${id}-condition`} value={condition} onChange={(e) => { setTried(false); setDraft((d) => ({ ...d, condition: e.target.value as Condition, value: '' })); }} data-testid="alert-condition-select">
            {CONDITIONS.map((c) => <option key={c.id} value={c.id}>{c.label}</option>)}
          </Select>
        </Field>
        {needsSymbol(condition) && (
          <div data-field="symbol">
            <p className="text-sm font-medium text-text" aria-hidden="true">Symbol</p>
            <div className="mt-1">
              <SymbolField value={draft.symbol} onChange={(v) => set('symbol', v)} placeholder="" className={fieldVariants()} testId="alert-symbol-input" ariaLabel="Symbol" invalid={Boolean(errors.symbol)} describedBy={errors.symbol ? `${id}-symbol-note` : undefined} openOnFocus={!errors.symbol} />
            </div>
            {errors.symbol ? <p id={`${id}-symbol-note`} className="mt-1 text-sm text-danger">{errors.symbol}</p>
              : last && <p className="mt-1 text-xs text-text-3">{last}</p>}
          </div>
        )}
        {needsValue(condition) && (
          <div data-field="value">
            <Field id={`${id}-value`} label={valueLabel(condition)} error={errors.value} help={condition === 'daily_pnl' ? 'A loss is a negative amount.' : undefined}>
              <Input id={`${id}-value`} inputMode="decimal" value={draft.value} onChange={(e) => set('value', e.target.value)} autoComplete="off" className="tabular-nums" {...invalid('value')} aria-describedby={errors.value || condition === 'daily_pnl' ? `${id}-value-note` : undefined} data-testid="alert-value-input" />
            </Field>
          </div>
        )}
        {condition === 'pct_change' && (
          <Field id={`${id}-window`} label="Measured" help="A window fires only once APEX has quotes from its whole length.">
            <Select id={`${id}-window`} value={draft.windowSecs} onChange={(e) => set('windowSecs', Number(e.target.value))} data-testid="alert-window-select">
              {WINDOWS.map((w) => <option key={w.secs} value={w.secs}>{w.label}</option>)}
            </Select>
          </Field>
        )}
        {condition === 'news_keyword' && (
          <>
            <div data-field="keyword">
              <Field id={`${id}-keyword`} label="Word or phrase" error={errors.keyword}>
                <Input id={`${id}-keyword`} value={draft.keyword} onChange={(e) => set('keyword', e.target.value)} autoComplete="off" aria-invalid={Boolean(errors.keyword)} aria-describedby={errors.keyword ? `${id}-keyword-note` : undefined} data-testid="alert-keyword-input" />
              </Field>
            </div>
            <Field id={`${id}-news`} label="Only for these symbols" help="Optional. Separate them with commas.">
              <Input id={`${id}-news`} value={draft.newsSymbols} onChange={(e) => set('newsSymbols', e.target.value)} autoComplete="off" aria-describedby={`${id}-news-note`} data-testid="alert-news-symbols" />
            </Field>
          </>
        )}
        <div className="text-sm text-text-2">
          {will && <p data-testid="alert-preview">{will}</p>}
          <p>Alerts tell you inside APEX. They never place orders.</p>
        </div>
        {error && <p role="alert" className="break-words text-sm text-danger" data-testid="alert-form-error">Could not create the alert: {error}</p>}
        <div className="flex justify-end gap-2">
          <Button onClick={onClose}>Cancel</Button>
          <Button type="submit" variant="primary" disabled={busy} data-testid="alert-save-button">Create alert</Button>
        </div>
      </form>
    </Modal>
  );
};
