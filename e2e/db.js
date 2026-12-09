const usePostgres = !!process.env.DATABASE_URL;

let pool, sqlite;

// Credentials get an append-only Merkle leaf index on insert: deleting a credential leaves a hole,
// so other leaves (and the inclusion paths clients hold) never move. The tree is depth 20.
const MAX_LEAF_INDEX = 2 ** Number(process.env.TREE_HEIGHT || 20) - 1;

if (usePostgres) {
  const { Pool } = require('pg');
  pool = new Pool({ connectionString: process.env.DATABASE_URL });
} else {
  const Database = require('better-sqlite3');
  sqlite = new Database('local.db');
  sqlite.pragma('journal_mode = WAL');
}

async function init() {
  if (usePostgres) {
    await pool.query(`
      CREATE TABLE IF NOT EXISTS credentials (
        id TEXT PRIMARY KEY,
        credential_id BYTEA NOT NULL,
        public_key BYTEA NOT NULL,
        counter INTEGER NOT NULL DEFAULT 0
      )
    `);
    await pool.query(`
      CREATE TABLE IF NOT EXISTS users (
        id TEXT PRIMARY KEY,
        email TEXT UNIQUE NOT NULL,
        created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
      )
    `);
    await pool.query(`
      CREATE TABLE IF NOT EXISTS user_credentials (
        id TEXT PRIMARY KEY,
        user_id TEXT NOT NULL REFERENCES users(id),
        credential_id BYTEA NOT NULL,
        public_key BYTEA NOT NULL,
        counter INTEGER NOT NULL DEFAULT 0
      )
    `);
    await pool.query(`
      CREATE TABLE IF NOT EXISTS api_keys (
        id TEXT PRIMARY KEY,
        user_id TEXT NOT NULL REFERENCES users(id),
        key_hash TEXT NOT NULL,
        key_prefix TEXT NOT NULL,
        secret_key_hash TEXT,
        secret_key_prefix TEXT,
        label TEXT NOT NULL DEFAULT '',
        allowed_origins TEXT NOT NULL DEFAULT '',
        created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
      )
    `);
    await pool.query(`
      CREATE TABLE IF NOT EXISTS proof_tokens (
        token_hash TEXT PRIMARY KEY,
        api_key_id TEXT NOT NULL,
        created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
        expires_at TIMESTAMPTZ NOT NULL
      )
    `);
    await pool.query(`
      CREATE TABLE IF NOT EXISTS email_verification_tokens (
        token_hash TEXT PRIMARY KEY,
        email TEXT NOT NULL,
        created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
        expires_at TIMESTAMPTZ NOT NULL
      )
    `);
    // Add email_verified column if it doesn't exist
    await pool.query(`
      DO $$ BEGIN
        ALTER TABLE users ADD COLUMN email_verified BOOLEAN NOT NULL DEFAULT FALSE;
      EXCEPTION WHEN duplicate_column THEN NULL; END $$;
    `);
    // Stable Merkle leaf index (see saveCredential). The backfill numbers existing rows in the
    // order getAllCredentials used before this column existed (ORDER BY id), so existing roots
    // do not change. The whole block runs exactly once: a second run hits duplicate_column on
    // the ALTER and rolls back as a no-op.
    await pool.query(`
      DO $$ BEGIN
        ALTER TABLE credentials ADD COLUMN leaf_index INTEGER;
        UPDATE credentials c SET leaf_index = r.rn
          FROM (SELECT id, ROW_NUMBER() OVER (ORDER BY id) - 1 AS rn FROM credentials) r
          WHERE r.id = c.id;
        ALTER TABLE credentials ALTER COLUMN leaf_index SET NOT NULL;
        CREATE SEQUENCE credentials_leaf_index_seq MINVALUE 0 MAXVALUE ${MAX_LEAF_INDEX} NO CYCLE;
        PERFORM setval('credentials_leaf_index_seq',
          COALESCE((SELECT MAX(leaf_index) FROM credentials), -1) + 1, false);
      EXCEPTION WHEN duplicate_column THEN NULL; END $$;
    `);
    await pool.query('CREATE UNIQUE INDEX IF NOT EXISTS credentials_leaf_index_idx ON credentials (leaf_index)');
    // Latency instrumentation (metrics.js): one row per timed event, from the server (request timings,
    // proof verification), the widget / SDK / phone page and the iOS app. `seq` with `run` dedupes a
    // client batch that is sent twice (keepalive flush + pagehide beacon).
    await pool.query(`
      CREATE TABLE IF NOT EXISTS metrics_events (
        id BIGSERIAL PRIMARY KEY,
        received_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
        session_id TEXT,
        source TEXT NOT NULL,
        run TEXT,
        seq INTEGER,
        flow TEXT,
        event TEXT NOT NULL,
        t_ms DOUBLE PRECISION,
        duration_ms DOUBLE PRECISION,
        bytes_up BIGINT,
        bytes_down BIGINT,
        ok BOOLEAN,
        meta JSONB
      )
    `);
    await pool.query('CREATE INDEX IF NOT EXISTS metrics_events_received_idx ON metrics_events (received_at)');
    await pool.query('CREATE INDEX IF NOT EXISTS metrics_events_session_idx ON metrics_events (session_id)');
    await pool.query(`CREATE UNIQUE INDEX IF NOT EXISTS metrics_events_client_seq_idx
      ON metrics_events (session_id, source, run, seq) WHERE seq IS NOT NULL`);
  } else {
    sqlite.exec(`
      CREATE TABLE IF NOT EXISTS credentials (
        id TEXT PRIMARY KEY,
        credential_id BLOB NOT NULL,
        public_key BLOB NOT NULL,
        counter INTEGER NOT NULL DEFAULT 0
      )
    `);
    sqlite.exec(`
      CREATE TABLE IF NOT EXISTS users (
        id TEXT PRIMARY KEY,
        email TEXT UNIQUE NOT NULL,
        created_at TEXT NOT NULL DEFAULT (datetime('now'))
      )
    `);
    sqlite.exec(`
      CREATE TABLE IF NOT EXISTS user_credentials (
        id TEXT PRIMARY KEY,
        user_id TEXT NOT NULL REFERENCES users(id),
        credential_id BLOB NOT NULL,
        public_key BLOB NOT NULL,
        counter INTEGER NOT NULL DEFAULT 0
      )
    `);
    sqlite.exec(`
      CREATE TABLE IF NOT EXISTS api_keys (
        id TEXT PRIMARY KEY,
        user_id TEXT NOT NULL REFERENCES users(id),
        key_hash TEXT NOT NULL,
        key_prefix TEXT NOT NULL,
        secret_key_hash TEXT,
        secret_key_prefix TEXT,
        label TEXT NOT NULL DEFAULT '',
        allowed_origins TEXT NOT NULL DEFAULT '',
        created_at TEXT NOT NULL DEFAULT (datetime('now'))
      )
    `);
    sqlite.exec(`
      CREATE TABLE IF NOT EXISTS proof_tokens (
        token_hash TEXT PRIMARY KEY,
        api_key_id TEXT NOT NULL,
        created_at TEXT NOT NULL DEFAULT (datetime('now')),
        expires_at TEXT NOT NULL
      )
    `);
    sqlite.exec(`
      CREATE TABLE IF NOT EXISTS email_verification_tokens (
        token_hash TEXT PRIMARY KEY,
        email TEXT NOT NULL,
        created_at TEXT NOT NULL DEFAULT (datetime('now')),
        expires_at TEXT NOT NULL
      )
    `);
    // Add email_verified column if it doesn't exist
    try {
      sqlite.exec(`ALTER TABLE users ADD COLUMN email_verified INTEGER NOT NULL DEFAULT 0`);
    } catch (e) {
      // Column already exists
    }
    // Stable Merkle leaf index, same migration as Postgres above: add + backfill atomically, once.
    sqlite.transaction(() => {
      try {
        sqlite.exec('ALTER TABLE credentials ADD COLUMN leaf_index INTEGER');
      } catch (e) {
        return; // Column already exists
      }
      sqlite.exec(`
        UPDATE credentials SET leaf_index = (
          SELECT r.rn FROM (SELECT id, ROW_NUMBER() OVER (ORDER BY id) - 1 AS rn FROM credentials) r
          WHERE r.id = credentials.id
        )
      `);
    })();
    sqlite.exec('CREATE UNIQUE INDEX IF NOT EXISTS credentials_leaf_index_idx ON credentials (leaf_index)');
    // sqlite's stand-in for the Postgres sequence: MAX(leaf_index) + 1 alone would hand the index of
    // the most recently deleted credential to the next one.
    sqlite.exec(`
      CREATE TABLE IF NOT EXISTS credential_leaf_seq (id INTEGER PRIMARY KEY CHECK (id = 1), next INTEGER NOT NULL);
      INSERT OR IGNORE INTO credential_leaf_seq (id, next) SELECT 1, COALESCE(MAX(leaf_index), -1) + 1 FROM credentials;
    `);
    // Same table as the Postgres branch above (see metrics.js).
    sqlite.exec(`
      CREATE TABLE IF NOT EXISTS metrics_events (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        received_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
        session_id TEXT,
        source TEXT NOT NULL,
        run TEXT,
        seq INTEGER,
        flow TEXT,
        event TEXT NOT NULL,
        t_ms REAL,
        duration_ms REAL,
        bytes_up INTEGER,
        bytes_down INTEGER,
        ok INTEGER,
        meta TEXT
      );
      CREATE INDEX IF NOT EXISTS metrics_events_received_idx ON metrics_events (received_at);
      CREATE INDEX IF NOT EXISTS metrics_events_session_idx ON metrics_events (session_id);
      CREATE UNIQUE INDEX IF NOT EXISTS metrics_events_client_seq_idx
        ON metrics_events (session_id, source, run, seq) WHERE seq IS NOT NULL;
    `);
  }
}

init().catch(err => {
  console.error('Failed to initialize database:', err);
  process.exit(1);
});

// Insert or update a credential. The leaf index is assigned once, on insert; a re-save of an
// existing id keeps its index. Returns { leafIndex }. Throws when the tree is full (2^20 leaves).
async function saveCredential(id, credentialID, publicKey, counter) {
  if (usePostgres) {
    const { rows } = await pool.query(
      `INSERT INTO credentials (id, credential_id, public_key, counter, leaf_index)
       VALUES ($1, $2, $3, $4, nextval('credentials_leaf_index_seq'))
       ON CONFLICT (id) DO UPDATE SET credential_id = $2, public_key = $3, counter = $4
       RETURNING leaf_index`,
      [id, Buffer.from(credentialID), Buffer.from(publicKey), counter]
    );
    return { leafIndex: rows[0].leaf_index };
  } else {
    return saveCredentialSqlite(id, Buffer.from(credentialID), Buffer.from(publicKey), counter);
  }
}

let saveCredentialSqlite = null;
if (!usePostgres) {
  saveCredentialSqlite = sqlite.transaction((id, credentialID, publicKey, counter) => {
    const existing = sqlite.prepare('SELECT leaf_index FROM credentials WHERE id = ?').get(id);
    if (existing) {
      sqlite.prepare('UPDATE credentials SET credential_id = ?, public_key = ?, counter = ? WHERE id = ?')
        .run(credentialID, publicKey, counter, id);
      return { leafIndex: existing.leaf_index };
    }
    const { next } = sqlite.prepare(
      `SELECT MAX(s.next, (SELECT COALESCE(MAX(leaf_index), -1) + 1 FROM credentials)) AS next
       FROM credential_leaf_seq s WHERE s.id = 1`
    ).get();
    if (next > MAX_LEAF_INDEX) throw new Error(`credential set is full (${MAX_LEAF_INDEX + 1} leaves)`);
    sqlite.prepare(
      'INSERT INTO credentials (id, credential_id, public_key, counter, leaf_index) VALUES (?, ?, ?, ?, ?)'
    ).run(id, credentialID, publicKey, counter, next);
    sqlite.prepare('UPDATE credential_leaf_seq SET next = ? WHERE id = 1').run(next + 1);
    return { leafIndex: next };
  });
}

async function getCredential(id) {
  if (usePostgres) {
    const { rows } = await pool.query('SELECT * FROM credentials WHERE id = $1', [id]);
    if (rows.length === 0) return null;
    const row = rows[0];
    return {
      credentialID: row.credential_id,
      credentialPublicKey: row.public_key,
      counter: row.counter,
    };
  } else {
    const row = sqlite.prepare('SELECT * FROM credentials WHERE id = ?').get(id);
    if (!row) return null;
    return {
      credentialID: row.credential_id,
      credentialPublicKey: row.public_key,
      counter: row.counter,
    };
  }
}

// Every credential as { id, public_key, leaf_index }, in leaf order (holes are simply absent).
async function getAllCredentials() {
  if (usePostgres) {
    const { rows } = await pool.query('SELECT id, public_key, leaf_index FROM credentials ORDER BY leaf_index');
    return rows;
  } else {
    return sqlite.prepare('SELECT id, public_key, leaf_index FROM credentials ORDER BY leaf_index').all();
  }
}

async function updateCounter(id, counter) {
  if (usePostgres) {
    await pool.query('UPDATE credentials SET counter = $1 WHERE id = $2', [counter, id]);
  } else {
    sqlite.prepare('UPDATE credentials SET counter = ? WHERE id = ?').run(counter, id);
  }
}

// Returns the freed leaf index, or null when no credential had that id. The index is never reused.
async function deleteCredential(id) {
  if (usePostgres) {
    const { rows } = await pool.query('DELETE FROM credentials WHERE id = $1 RETURNING leaf_index', [id]);
    return rows.length ? rows[0].leaf_index : null;
  } else {
    const row = sqlite.prepare('DELETE FROM credentials WHERE id = ? RETURNING leaf_index').get(id);
    return row ? row.leaf_index : null;
  }
}

// --- User functions ---

async function createUser(id, email) {
  if (usePostgres) {
    await pool.query('INSERT INTO users (id, email) VALUES ($1, $2)', [id, email]);
  } else {
    sqlite.prepare('INSERT INTO users (id, email) VALUES (?, ?)').run(id, email);
  }
}

async function getUserByEmail(email) {
  if (usePostgres) {
    const { rows } = await pool.query('SELECT * FROM users WHERE email = $1', [email]);
    return rows[0] || null;
  } else {
    return sqlite.prepare('SELECT * FROM users WHERE email = ?').get(email) || null;
  }
}

async function getUserById(id) {
  if (usePostgres) {
    const { rows } = await pool.query('SELECT * FROM users WHERE id = $1', [id]);
    return rows[0] || null;
  } else {
    return sqlite.prepare('SELECT * FROM users WHERE id = ?').get(id) || null;
  }
}

// --- User credential functions ---

async function saveUserCredential(id, userId, credentialID, publicKey, counter) {
  if (usePostgres) {
    await pool.query(
      'INSERT INTO user_credentials (id, user_id, credential_id, public_key, counter) VALUES ($1, $2, $3, $4, $5)',
      [id, userId, Buffer.from(credentialID), Buffer.from(publicKey), counter]
    );
  } else {
    sqlite.prepare(
      'INSERT INTO user_credentials (id, user_id, credential_id, public_key, counter) VALUES (?, ?, ?, ?, ?)'
    ).run(id, userId, Buffer.from(credentialID), Buffer.from(publicKey), counter);
  }
}

async function getUserCredentials(userId) {
  if (usePostgres) {
    const { rows } = await pool.query('SELECT * FROM user_credentials WHERE user_id = $1', [userId]);
    return rows;
  } else {
    return sqlite.prepare('SELECT * FROM user_credentials WHERE user_id = ?').all(userId);
  }
}

async function getUserCredentialById(id) {
  if (usePostgres) {
    const { rows } = await pool.query('SELECT * FROM user_credentials WHERE id = $1', [id]);
    if (rows.length === 0) return null;
    const row = rows[0];
    return {
      id: row.id,
      userId: row.user_id,
      credentialID: row.credential_id,
      credentialPublicKey: row.public_key,
      counter: row.counter,
    };
  } else {
    const row = sqlite.prepare('SELECT * FROM user_credentials WHERE id = ?').get(id);
    if (!row) return null;
    return {
      id: row.id,
      userId: row.user_id,
      credentialID: row.credential_id,
      credentialPublicKey: row.public_key,
      counter: row.counter,
    };
  }
}

async function updateUserCredentialCounter(id, counter) {
  if (usePostgres) {
    await pool.query('UPDATE user_credentials SET counter = $1 WHERE id = $2', [counter, id]);
  } else {
    sqlite.prepare('UPDATE user_credentials SET counter = ? WHERE id = ?').run(counter, id);
  }
}

// --- API key functions ---

async function createApiKey(id, userId, keyHash, keyPrefix, secretKeyHash, secretKeyPrefix, label, allowedOrigins) {
  if (usePostgres) {
    await pool.query(
      'INSERT INTO api_keys (id, user_id, key_hash, key_prefix, secret_key_hash, secret_key_prefix, label, allowed_origins) VALUES ($1, $2, $3, $4, $5, $6, $7, $8)',
      [id, userId, keyHash, keyPrefix, secretKeyHash, secretKeyPrefix, label, allowedOrigins || '']
    );
  } else {
    sqlite.prepare(
      'INSERT INTO api_keys (id, user_id, key_hash, key_prefix, secret_key_hash, secret_key_prefix, label, allowed_origins) VALUES (?, ?, ?, ?, ?, ?, ?, ?)'
    ).run(id, userId, keyHash, keyPrefix, secretKeyHash, secretKeyPrefix, label, allowedOrigins || '');
  }
}

async function getApiKeysByUser(userId) {
  if (usePostgres) {
    const { rows } = await pool.query(
      'SELECT id, key_prefix, secret_key_prefix, label, allowed_origins, created_at FROM api_keys WHERE user_id = $1 ORDER BY created_at DESC',
      [userId]
    );
    return rows;
  } else {
    return sqlite.prepare(
      'SELECT id, key_prefix, secret_key_prefix, label, allowed_origins, created_at FROM api_keys WHERE user_id = ? ORDER BY created_at DESC'
    ).all(userId);
  }
}

async function getApiKeyByHash(keyHash) {
  if (usePostgres) {
    const { rows } = await pool.query('SELECT * FROM api_keys WHERE key_hash = $1', [keyHash]);
    return rows[0] || null;
  } else {
    return sqlite.prepare('SELECT * FROM api_keys WHERE key_hash = ?').get(keyHash) || null;
  }
}

async function deleteApiKey(id, userId) {
  if (usePostgres) {
    const { rowCount } = await pool.query('DELETE FROM api_keys WHERE id = $1 AND user_id = $2', [id, userId]);
    return rowCount > 0;
  } else {
    const result = sqlite.prepare('DELETE FROM api_keys WHERE id = ? AND user_id = ?').run(id, userId);
    return result.changes > 0;
  }
}

// --- Secret key lookup ---

async function getApiKeyBySecretHash(secretKeyHash) {
  if (usePostgres) {
    const { rows } = await pool.query('SELECT * FROM api_keys WHERE secret_key_hash = $1', [secretKeyHash]);
    return rows[0] || null;
  } else {
    return sqlite.prepare('SELECT * FROM api_keys WHERE secret_key_hash = ?').get(secretKeyHash) || null;
  }
}

// --- Proof token functions ---

async function storeProofToken(tokenHash, apiKeyId, expiresAt) {
  if (usePostgres) {
    await pool.query(
      'INSERT INTO proof_tokens (token_hash, api_key_id, expires_at) VALUES ($1, $2, $3)',
      [tokenHash, apiKeyId, expiresAt]
    );
  } else {
    sqlite.prepare(
      'INSERT INTO proof_tokens (token_hash, api_key_id, expires_at) VALUES (?, ?, ?)'
    ).run(tokenHash, apiKeyId, expiresAt);
  }
}

async function validateProofToken(tokenHash) {
  if (usePostgres) {
    const { rows } = await pool.query(
      'SELECT * FROM proof_tokens WHERE token_hash = $1 AND expires_at > NOW()',
      [tokenHash]
    );
    return rows[0] || null;
  } else {
    return sqlite.prepare(
      "SELECT * FROM proof_tokens WHERE token_hash = ? AND expires_at > datetime('now')"
    ).get(tokenHash) || null;
  }
}

async function deleteExpiredProofTokens() {
  if (usePostgres) {
    await pool.query('DELETE FROM proof_tokens WHERE expires_at < NOW()');
  } else {
    sqlite.prepare("DELETE FROM proof_tokens WHERE expires_at < datetime('now')").run();
  }
}

// --- Email verification token functions ---

async function storeEmailVerificationToken(tokenHash, email, expiresAt) {
  if (usePostgres) {
    // Delete any existing tokens for this email first
    await pool.query('DELETE FROM email_verification_tokens WHERE email = $1', [email]);
    await pool.query(
      'INSERT INTO email_verification_tokens (token_hash, email, expires_at) VALUES ($1, $2, $3)',
      [tokenHash, email, expiresAt]
    );
  } else {
    sqlite.prepare('DELETE FROM email_verification_tokens WHERE email = ?').run(email);
    sqlite.prepare(
      'INSERT INTO email_verification_tokens (token_hash, email, expires_at) VALUES (?, ?, ?)'
    ).run(tokenHash, email, expiresAt);
  }
}

async function validateEmailVerificationToken(tokenHash) {
  if (usePostgres) {
    const { rows } = await pool.query(
      'SELECT * FROM email_verification_tokens WHERE token_hash = $1 AND expires_at > NOW()',
      [tokenHash]
    );
    return rows[0] || null;
  } else {
    return sqlite.prepare(
      "SELECT * FROM email_verification_tokens WHERE token_hash = ? AND expires_at > datetime('now')"
    ).get(tokenHash) || null;
  }
}

async function deleteEmailVerificationToken(tokenHash) {
  if (usePostgres) {
    await pool.query('DELETE FROM email_verification_tokens WHERE token_hash = $1', [tokenHash]);
  } else {
    sqlite.prepare('DELETE FROM email_verification_tokens WHERE token_hash = ?').run(tokenHash);
  }
}

async function deleteExpiredEmailVerificationTokens() {
  if (usePostgres) {
    await pool.query('DELETE FROM email_verification_tokens WHERE expires_at < NOW()');
  } else {
    sqlite.prepare("DELETE FROM email_verification_tokens WHERE expires_at < datetime('now')").run();
  }
}

async function setEmailVerified(userId) {
  if (usePostgres) {
    await pool.query('UPDATE users SET email_verified = TRUE WHERE id = $1', [userId]);
  } else {
    sqlite.prepare('UPDATE users SET email_verified = 1 WHERE id = ?').run(userId);
  }
}

// --- Metrics (see metrics.js) ---

// Insert a batch of metric rows. Each row: { sessionId, source, run, seq, flow, event, tMs, durationMs,
// bytesUp, bytesDown, ok, meta, receivedAt }. A client row that was already stored (same session,
// source, run and seq) is skipped. Returns the number of rows inserted.
async function insertMetrics(rows) {
  if (!rows.length) return 0;
  const toMeta = (m) => (m == null ? null : JSON.stringify(m));
  const toBool = (v) => (v == null ? null : Boolean(v));
  const COLS = 13;
  if (usePostgres) {
    const values = [];
    const params = [];
    rows.forEach((r, i) => {
      const base = i * COLS;
      values.push(`(${Array.from({ length: COLS }, (_, j) => `$${base + j + 1}`).join(', ')})`);
      params.push(r.sessionId ?? null, r.source, r.run ?? null, r.seq ?? null, r.flow ?? null, r.event,
        r.tMs ?? null, r.durationMs ?? null, r.bytesUp ?? null, r.bytesDown ?? null, toBool(r.ok), toMeta(r.meta),
        r.receivedAt ?? new Date());
    });
    const { rowCount } = await pool.query(
      `INSERT INTO metrics_events (session_id, source, run, seq, flow, event, t_ms, duration_ms, bytes_up, bytes_down, ok, meta, received_at)
       VALUES ${values.join(', ')} ON CONFLICT DO NOTHING`,
      params
    );
    return rowCount;
  }
  const stmt = sqlite.prepare(
    `INSERT OR IGNORE INTO metrics_events (session_id, source, run, seq, flow, event, t_ms, duration_ms, bytes_up, bytes_down, ok, meta, received_at)
     VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)`
  );
  let n = 0;
  sqlite.transaction(() => {
    for (const r of rows) {
      const ok = toBool(r.ok);
      n += stmt.run(r.sessionId ?? null, r.source, r.run ?? null, r.seq ?? null, r.flow ?? null, r.event,
        r.tMs ?? null, r.durationMs ?? null, r.bytesUp ?? null, r.bytesDown ?? null, ok == null ? null : (ok ? 1 : 0),
        toMeta(r.meta), (r.receivedAt ?? new Date()).toISOString()).changes;
    }
  })();
  return n;
}

// Rows with id > afterId, received in [since, until) (ISO strings or null), oldest first, at most
// `limit`. Plain objects with meta parsed and received_at as an ISO string.
async function exportMetrics({ afterId = 0, since = null, until = null, limit = 10000 } = {}) {
  const normalize = (r) => ({
    id: Number(r.id),
    received_at: r.received_at instanceof Date ? r.received_at.toISOString() : r.received_at,
    session_id: r.session_id, source: r.source, run: r.run, seq: r.seq, flow: r.flow, event: r.event,
    t_ms: r.t_ms, duration_ms: r.duration_ms,
    bytes_up: r.bytes_up == null ? null : Number(r.bytes_up),
    bytes_down: r.bytes_down == null ? null : Number(r.bytes_down),
    ok: r.ok == null ? null : Boolean(r.ok),
    meta: typeof r.meta === 'string' ? JSON.parse(r.meta) : r.meta,
  });
  if (usePostgres) {
    const { rows } = await pool.query(
      `SELECT * FROM metrics_events WHERE id > $1
         AND ($2::timestamptz IS NULL OR received_at >= $2) AND ($3::timestamptz IS NULL OR received_at < $3)
       ORDER BY id LIMIT $4`,
      [afterId, since, until, limit]
    );
    return rows.map(normalize);
  }
  return sqlite.prepare(
    `SELECT * FROM metrics_events WHERE id > ?
       AND (? IS NULL OR received_at >= ?) AND (? IS NULL OR received_at < ?)
     ORDER BY id LIMIT ?`
  ).all(afterId, since, since, until, until, limit).map(normalize);
}

// The rows of one session for the dashboard's session timeline: `id` is a full session id or a
// unique prefix (hex). The handoff family comes along: the parent (from session_created's parentId)
// and every child session created within two hours of it. Oldest first.
async function sessionMetrics(id) {
  if (!/^[0-9a-f]{6,64}$/i.test(id || '')) return { error: 'bad_id' };
  const prefix = id.toLowerCase();
  const parseMeta = (m) => (typeof m === 'string' ? JSON.parse(m) : m);
  const normalizeRow = (r) => ({
    id: Number(r.id),
    received_at: r.received_at instanceof Date ? r.received_at.toISOString() : r.received_at,
    session_id: r.session_id, source: r.source, run: r.run, seq: r.seq, flow: r.flow, event: r.event,
    t_ms: r.t_ms, duration_ms: r.duration_ms,
    bytes_up: r.bytes_up == null ? null : Number(r.bytes_up),
    bytes_down: r.bytes_down == null ? null : Number(r.bytes_down),
    ok: r.ok == null ? null : Boolean(r.ok),
    meta: parseMeta(r.meta),
  });
  // `?` placeholders for both drivers.
  const q = async (sql, params) => {
    if (!usePostgres) return sqlite.prepare(sql).all(...params);
    let i = 0;
    return (await pool.query(sql.replace(/\?/g, () => `$${++i}`), params)).rows;
  };

  const matches = (await q('SELECT DISTINCT session_id FROM metrics_events WHERE session_id LIKE ? LIMIT 5', [`${prefix}%`])).map((r) => r.session_id);
  if (!matches.length) return { error: 'not_found' };
  if (matches.length > 1 && !matches.includes(prefix)) return { error: 'ambiguous', matches };
  const sessionId = matches.includes(prefix) ? prefix : matches[0];

  const createdRow = async (sid) => (await q("SELECT received_at, meta FROM metrics_events WHERE session_id = ? AND source = 'server' AND event = 'session_created' LIMIT 1", [sid]))[0];
  const own = await createdRow(sessionId);
  const rootId = (own && parseMeta(own.meta)?.parentId) || sessionId;
  const root = rootId === sessionId ? own : await createdRow(rootId);
  const ids = new Set([sessionId, rootId]);
  if (root) {
    const from = new Date(root.received_at);
    const until = new Date(from.getTime() + 2 * 3600 * 1000);
    const kids = usePostgres
      ? await q("SELECT session_id FROM metrics_events WHERE received_at >= ? AND received_at < ? AND source = 'server' AND event = 'session_created' AND meta->>'parentId' = ?", [from, until, rootId])
      : await q("SELECT session_id FROM metrics_events WHERE received_at >= ? AND received_at < ? AND source = 'server' AND event = 'session_created' AND json_extract(meta, '$.parentId') = ?", [from.toISOString(), until.toISOString(), rootId]);
    for (const k of kids) ids.add(k.session_id);
  }
  const list = [...ids];
  const rows = usePostgres
    ? (await pool.query('SELECT * FROM metrics_events WHERE session_id = ANY($1) ORDER BY id LIMIT 20000', [list])).rows
    : sqlite.prepare(`SELECT * FROM metrics_events WHERE session_id IN (${list.map(() => '?').join(',')}) ORDER BY id LIMIT 20000`).all(...list);
  return { rows: rows.map(normalizeRow), rootId, matched: sessionId };
}

module.exports = {
  init, MAX_LEAF_INDEX,
  saveCredential, getCredential, getAllCredentials, updateCounter, deleteCredential,
  createUser, getUserByEmail, getUserById,
  saveUserCredential, getUserCredentials, getUserCredentialById, updateUserCredentialCounter,
  createApiKey, getApiKeysByUser, getApiKeyByHash, getApiKeyBySecretHash, deleteApiKey,
  storeProofToken, validateProofToken, deleteExpiredProofTokens,
  storeEmailVerificationToken, validateEmailVerificationToken, deleteEmailVerificationToken,
  deleteExpiredEmailVerificationTokens, setEmailVerified,
  insertMetrics, exportMetrics, sessionMetrics,
};
