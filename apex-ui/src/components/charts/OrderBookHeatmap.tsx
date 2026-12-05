import React, { useEffect, useRef, useCallback } from 'react';
import { formatPrice, formatVolume } from '../../lib/format';
import { chartTheme, useThemeTick, withAlpha, type ChartTheme } from '../../lib/chartTheme';

interface OrderBookLevel {
  price: number;
  quantity: number;
}

interface OrderBookHeatmapProps {
  bids: OrderBookLevel[];
  asks: OrderBookLevel[];
  spread?: number;
  maxDepth?: number;
  /** Decides how prices are written. */
  symbol?: string;
  /** The levels are made up around a quote rather than read from a venue. */
  estimated?: boolean;
}

/** Depth-chart colors derived from the active theme tokens. */
function heatmapColors(t: ChartTheme) {
  return {
    bidFill: withAlpha(t.bull, 35),
    bidStroke: withAlpha(t.bull, 70),
    askFill: withAlpha(t.bear, 35),
    askStroke: withAlpha(t.bear, 70),
    background: t.background,
    gridLine: t.grid,
    text: t.text,
    textMuted: t.textMuted,
    midLine: t.accent,
  };
}
type HeatmapColors = ReturnType<typeof heatmapColors>;

function drawOrderBook(
  ctx: CanvasRenderingContext2D,
  width: number,
  height: number,
  bids: OrderBookLevel[],
  asks: OrderBookLevel[],
  dpr: number,
  C: HeatmapColors,
  symbol?: string,
  estimated?: boolean,
): void {
  ctx.save();
  ctx.scale(dpr, dpr);

  const logicalW = width / dpr;
  const logicalH = height / dpr;
  const midX = logicalW / 2;
  const padding = { top: 24, bottom: 20, left: 0, right: 0 };
  const chartH = logicalH - padding.top - padding.bottom;

  // Clear
  ctx.fillStyle = C.background;
  ctx.fillRect(0, 0, logicalW, logicalH);

  if (bids.length === 0 && asks.length === 0) {
    ctx.font = '11px "JetBrains Mono", monospace';
    ctx.fillStyle = C.textMuted;
    ctx.textAlign = 'center';
    ctx.fillText('No order book data', midX, logicalH / 2);
    ctx.restore();
    return;
  }

  // Compute cumulative depths
  const bidCum: number[] = [];
  let cum = 0;
  for (const level of bids) {
    cum += level.quantity;
    bidCum.push(cum);
  }

  const askCum: number[] = [];
  cum = 0;
  for (const level of asks) {
    cum += level.quantity;
    askCum.push(cum);
  }

  const maxCum = Math.max(bidCum[bidCum.length - 1] ?? 0, askCum[askCum.length - 1] ?? 0, 1);

  // Draw center line
  ctx.strokeStyle = C.midLine;
  ctx.lineWidth = 1;
  ctx.setLineDash([4, 4]);
  ctx.beginPath();
  ctx.moveTo(midX, padding.top);
  ctx.lineTo(midX, logicalH - padding.bottom);
  ctx.stroke();
  ctx.setLineDash([]);

  // Header
  ctx.font = '10px "JetBrains Mono", monospace';
  ctx.fillStyle = C.text;
  ctx.textAlign = 'left';
  ctx.fillText('Bids', 8, 14);
  ctx.textAlign = 'right';
  ctx.fillText('Asks', logicalW - 8, 14);

  // Said on the picture too, so that a picture of it carries the word with it.
  if (estimated) {
    ctx.textAlign = 'center';
    ctx.fillStyle = C.text;
    ctx.fillText('Estimated', midX, 14);
  }

  // Draw bid side (left, from center going left)
  const bidBarWidth = midX - 4;
  drawSide(ctx, bids, bidCum, maxCum, {
    x: 0,
    y: padding.top,
    width: bidBarWidth,
    height: chartH,
    fillStyle: C.bidFill,
    strokeStyle: C.bidStroke,
    direction: 'left',
  });

  // Draw ask side (right, from center going right)
  const askBarWidth = midX - 4;
  drawSide(ctx, asks, askCum, maxCum, {
    x: midX + 4,
    y: padding.top,
    width: askBarWidth,
    height: chartH,
    fillStyle: C.askFill,
    strokeStyle: C.askStroke,
    direction: 'right',
  });

  // Price labels
  ctx.font = '9px "JetBrains Mono", monospace';
  ctx.fillStyle = C.textMuted;

  const maxLevels = Math.min(bids.length, Math.floor(chartH / 14));
  const bidStep = Math.max(1, Math.floor(bids.length / maxLevels));
  for (let i = 0; i < bids.length && i < maxLevels * bidStep; i += bidStep) {
    const rowY = padding.top + (i / Math.max(bids.length - 1, 1)) * chartH;
    ctx.textAlign = 'right';
    ctx.fillText(formatPrice(bids[i].price, symbol), midX - 8, rowY + 3);
  }

  const askMaxLevels = Math.min(asks.length, Math.floor(chartH / 14));
  const askStep = Math.max(1, Math.floor(asks.length / askMaxLevels));
  for (let i = 0; i < asks.length && i < askMaxLevels * askStep; i += askStep) {
    const rowY = padding.top + (i / Math.max(asks.length - 1, 1)) * chartH;
    ctx.textAlign = 'left';
    ctx.fillText(formatPrice(asks[i].price, symbol), midX + 8, rowY + 3);
  }

  // Bottom summary
  ctx.font = '9px "JetBrains Mono", monospace';
  ctx.textAlign = 'left';
  ctx.fillStyle = C.bidStroke;
  ctx.fillText(`Σ ${formatVolume(bidCum[bidCum.length - 1] ?? 0)}`, 8, logicalH - 6);
  ctx.textAlign = 'right';
  ctx.fillStyle = C.askStroke;
  ctx.fillText(`Σ ${formatVolume(askCum[askCum.length - 1] ?? 0)}`, logicalW - 8, logicalH - 6);

  ctx.restore();
}

interface SideConfig {
  x: number;
  y: number;
  width: number;
  height: number;
  fillStyle: string;
  strokeStyle: string;
  direction: 'left' | 'right';
}

function drawSide(
  ctx: CanvasRenderingContext2D,
  levels: OrderBookLevel[],
  cumulative: number[],
  maxCum: number,
  config: SideConfig,
): void {
  if (levels.length === 0) return;

  const { x, y, width, height, fillStyle, strokeStyle, direction } = config;

  ctx.fillStyle = fillStyle;
  ctx.strokeStyle = strokeStyle;
  ctx.lineWidth = 1;
  ctx.beginPath();

  const levelCount = levels.length;
  const rowH = height / levelCount;

  if (direction === 'left') {
    ctx.moveTo(x + width, y);
    for (let i = 0; i < levelCount; i++) {
      const barW = (cumulative[i] / maxCum) * width;
      const rowTop = y + i * rowH;
      ctx.lineTo(x + width - barW, rowTop);
      ctx.lineTo(x + width - barW, rowTop + rowH);
    }
    ctx.lineTo(x + width, y + height);
  } else {
    ctx.moveTo(x, y);
    for (let i = 0; i < levelCount; i++) {
      const barW = (cumulative[i] / maxCum) * width;
      const rowTop = y + i * rowH;
      ctx.lineTo(x + barW, rowTop);
      ctx.lineTo(x + barW, rowTop + rowH);
    }
    ctx.lineTo(x, y + height);
  }

  ctx.closePath();
  ctx.fill();
  ctx.stroke();
}

const OrderBookHeatmapInner: React.FC<OrderBookHeatmapProps> = ({
  bids,
  asks,
  symbol,
  estimated,
}) => {
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const containerRef = useRef<HTMLDivElement>(null);
  const bidsRef = useRef(bids);
  const asksRef = useRef(asks);
  const symbolRef = useRef(symbol);
  symbolRef.current = symbol;
  const estimatedRef = useRef(estimated);
  estimatedRef.current = estimated;
  // Recomputed every render; a theme change re-renders through useThemeTick and redraws below.
  const colorsRef = useRef<HeatmapColors>(heatmapColors(chartTheme()));
  colorsRef.current = heatmapColors(chartTheme());
  const themeTick = useThemeTick();

  bidsRef.current = bids;
  asksRef.current = asks;

  const draw = useCallback(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;

    const ctx = canvas.getContext('2d');
    if (!ctx) return;

    drawOrderBook(ctx, canvas.width, canvas.height, bidsRef.current, asksRef.current, window.devicePixelRatio || 1, colorsRef.current, symbolRef.current, estimatedRef.current);
  }, []);

  // Draw when there is something new to draw: depth, instrument or theme.
  useEffect(() => { draw(); }, [bids, asks, symbol, estimated, themeTick, draw]);

  useEffect(() => {
    const container = containerRef.current;
    const canvas = canvasRef.current;
    if (!container || !canvas) return;

    const handleResize = () => {
      const dpr = window.devicePixelRatio || 1;
      const rect = container.getBoundingClientRect();
      canvas.width = rect.width * dpr;
      canvas.height = rect.height * dpr;
      canvas.style.width = `${rect.width}px`;
      canvas.style.height = `${rect.height}px`;
      draw();
    };

    handleResize();
    const resizeObserver = new ResizeObserver(handleResize);
    resizeObserver.observe(container);

    return () => resizeObserver.disconnect();
  }, [draw]);

  const best = (levels: OrderBookLevel[]) => (levels.length > 0 ? formatPrice(levels[0].price, symbol) : 'none');
  return (
    <div className="flex h-full flex-col" data-testid="orderbook-heatmap">
      <div ref={containerRef} className="min-h-0 flex-1">
        <canvas
          ref={canvasRef}
          className="block h-full w-full"
          role="img"
          aria-label={`${estimated ? 'Estimated depth' : 'Depth'} for ${symbol ?? 'this symbol'}: best bid ${best(bids)}, best ask ${best(asks)}, ${bids.length + asks.length} levels`}
        />
      </div>
    </div>
  );
};

export const OrderBookHeatmap = React.memo(OrderBookHeatmapInner);
OrderBookHeatmap.displayName = 'OrderBookHeatmap';
