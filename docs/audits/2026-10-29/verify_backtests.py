"""Independent cash/fee arithmetic for the native results captured in this audit.
Run from the repository root with PYTHONPATH=apex-python and the project virtualenv.
"""
import json
from pathlib import Path

from runtime.event_bridge import Worker

ROOT = Path(__file__).resolve().parent


def verify():
    captured = json.loads((ROOT / 'captured-history.json').read_text())
    expected = json.loads((ROOT / 'native-backtests.json').read_text())
    results = []
    for case in expected['results']:
        worker = Worker()
        worker.request({'op': 'init', 'path': str(ROOT / 'strategies' / case['strategy']),
                        'params': {'symbol': 'BTC-USD'}})
        cash, entry, entry_fee = 100000.0, None, 0.0
        closed = []
        for raw in captured['bars']:
            reply = worker.request({'op': 'bar', 'bar': raw})
            for signal in reply['signals']:
                if signal['direction'] == 'long' and entry is None:
                    fill = raw['close'] * 1.0002
                    fee = fill * 0.0003
                    if cash >= fill + fee:
                        cash -= fill + fee
                        entry, entry_fee = fill, fee
                elif signal['direction'] == 'flat' and entry is not None:
                    fill = raw['close'] * 0.9998
                    fee = fill * 0.0003
                    cash += fill - fee
                    closed.append(fill - entry - entry_fee - fee)
                    entry = None
        if entry is not None:
            fill = captured['bars'][-1]['close'] * 0.9998
            fee = fill * 0.0003
            cash += fill - fee
            closed.append(fill - entry - entry_fee - fee)
        assert len(closed) == case['closed_trades'], (case['strategy'], closed)
        assert abs(cash - case['final_equity']) < 0.011, (case['strategy'], cash)
        assert abs(sum(closed) - (cash - 100000)) < 1e-8
        results.append({'strategy': case['strategy'], 'closed_trades': len(closed),
                        'independent_final_equity': cash, 'matches_native_ui': True})
    return {'historical_bars': len(captured['bars']), 'results': results}


if __name__ == '__main__':
    print(json.dumps(verify(), indent=2))
