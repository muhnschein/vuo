#!/usr/bin/env python3
import os
import re
import sqlite3
import sys

FIXTURE_DATA = """
-- Data an upgrade must carry across. The outbox is the part that cannot be
-- re-fetched (§9.4), so it is what this fixture exists to protect.
INSERT INTO categories (id, title) VALUES (1, 'News');
INSERT INTO feeds (id, category_id, title) VALUES (10, 1, 'Fixture Feed');
INSERT INTO entries (id, feed_id, status, title) VALUES (100, 10, 'unread', 'Fixture entry');
INSERT INTO entries (id, feed_id, status, title) VALUES (101, 10, 'read', 'Another');
INSERT INTO outbox (entry_id, field, value, queued_at) VALUES (100, 'status', 'read', 1700000000);
INSERT INTO outbox (entry_id, field, value, queued_at) VALUES (101, 'starred', '1', 1700000001);
"""


def migrations_up_to(root, want):
    src = open(f"{root}/crates/vuo-core/src/db/migrations.rs").read()
    src = src.split("#[cfg(test)]")[0]
    steps = re.findall(
        r'version:\s*(\d+),\s*name:\s*"[^"]*",\s*sql:\s*r?(#*)"(.*?)"\2', src, re.S
    )
    sql = {int(v): s for v, _, s in steps if int(v) <= want}
    if sorted(sql) != list(range(1, want + 1)):
        sys.exit(f"parsed migrations {sorted(sql)} out of migrations.rs, need 1 to {want}")
    return [sql[v] for v in sorted(sql)]


def main():
    if len(sys.argv) != 2:
        sys.exit(f"usage: {sys.argv[0]} <schema version>")
    version = int(sys.argv[1])
    root = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
    migrations = migrations_up_to(root, version)
    out = f"{root}/crates/vuo-core/tests/fixtures/schema/v{version}.sqlite"
    os.makedirs(os.path.dirname(out), exist_ok=True)
    if os.path.exists(out):
        os.remove(out)

    conn = sqlite3.connect(out)
    try:
        for sql in migrations:
            conn.executescript(sql)
        conn.executescript(f"PRAGMA user_version = {version};")
        conn.executescript(FIXTURE_DATA)
        conn.commit()
        rows = conn.execute("SELECT COUNT(*) FROM outbox").fetchone()[0]
        got = conn.execute("PRAGMA user_version").fetchone()[0]
    finally:
        conn.close()

    assert got == version, f"user_version is {got}, expected {version}"
    print(f"wrote {out} ({os.path.getsize(out)} bytes, user_version={got}, {rows} outbox rows)")


if __name__ == "__main__":
    main()
