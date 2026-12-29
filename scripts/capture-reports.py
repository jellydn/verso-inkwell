#!/usr/bin/env python3
"""Capture the manual and crash report sheets from Home without sending a report."""
import sim

OUT = sim.out_dir('reports')


def main():
    books = sim.books(OUT / 'books', 'search.epub')
    state = sim.state(OUT / 'state' / 'manual', books,
                      {'drawer_tiles': ['report', 'bluetooth', 'dark_mode', 'orientation',
                                        'refresh', 'transfer', 'settings']})
    sim.run(OUT / 'manual.png', ['--swipe', '636,20,636,900', '--tap', '196,431'],
            state, books)

    state = sim.state(OUT / 'state' / 'crash', books)
    reports = state / 'device' / 'verso' / 'reports'
    reports.mkdir(parents=True)
    (reports / 'crash-20261122-123000.txt').write_text('Simulated crash')
    sim.run(OUT / 'crash.png', ['--tap', '636,1415'], state, books)


if __name__ == '__main__':
    main()
