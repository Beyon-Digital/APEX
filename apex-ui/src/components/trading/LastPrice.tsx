import React from 'react';
import { Clock } from 'lucide-react';
import { formatPrice } from '../../lib/format';
import { quoteAge } from '../../lib/quoteAge';
import type { QuoteDto } from '../../lib/types';

/** A price that is more than a minute old says so, in words. */
export const LastPrice: React.FC<{ quote: QuoteDto | undefined; symbol: string }> = ({ quote, symbol }) => {
  if (!quote || !(quote.last > 0)) return <span title="No price yet">—</span>;
  const age = quoteAge(quote.updated_at);
  return (
    <span title={age.title}>
      {age.stale && (
        <span className="mr-1 text-text-3">
          <Clock size={16} strokeWidth={1.5} className="mr-1 inline align-text-bottom" aria-hidden="true" />
          {age.label}
        </span>
      )}
      {formatPrice(quote.last, symbol)}
    </span>
  );
};
