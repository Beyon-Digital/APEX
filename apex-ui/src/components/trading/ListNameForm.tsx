import React, { useEffect, useId, useState } from 'react';
import { Button } from '../ui/button';
import { Input } from '../ui/input';

interface Props {
  label: string;
  initial: string;
  /** Returns why the name will not do, or `null` once saved. */
  save: (name: string) => string | null;
  onDone: () => void;
  inputRef: React.RefObject<HTMLInputElement>;
}

/** Name a new watchlist, or rename one, in place. */
export const ListNameForm: React.FC<Props> = ({ label, initial, save, onDone, inputRef }) => {
  const [name, setName] = useState(initial);
  const [error, setError] = useState<string | null>(null);
  const id = useId();
  useEffect(() => { inputRef.current?.focus(); }, [inputRef]);

  const submit = (event: React.FormEvent) => {
    event.preventDefault();
    const refused = save(name);
    setError(refused);
    if (!refused) onDone();
  };

  return (
    <form
      onSubmit={submit}
      onKeyDown={(event) => { if (event.key === 'Escape') { event.stopPropagation(); onDone(); } }}
      className="shrink-0 border-b border-border px-3 py-2"
      data-testid="watchlist-name-form"
    >
      <label htmlFor={id} className="text-sm font-medium text-text">{label}</label>
      <Input
        ref={inputRef}
        id={id}
        size="compact"
        className="mt-1"
        value={name}
        onChange={(e) => { setName(e.target.value); setError(null); }}
        aria-invalid={Boolean(error)}
        aria-describedby={error ? `${id}-error` : undefined}
        autoComplete="off"
        data-testid="watchlist-name-input"
      />
      {error && <p id={`${id}-error`} role="alert" className="mt-1 text-sm text-danger" data-testid="watchlist-name-error">{error}</p>}
      <div className="mt-2 flex justify-end gap-2">
        <Button size="compact" variant="ghost" onClick={onDone}>Cancel</Button>
        <Button size="compact" type="submit" data-testid="watchlist-name-save">Save</Button>
      </div>
    </form>
  );
};
