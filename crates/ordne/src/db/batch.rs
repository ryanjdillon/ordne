use rusqlite::Connection;
use crate::error::Result;

const DEFAULT_BATCH_SIZE: usize = 5_000;

/// Wraps a SQLite connection with batched transaction commits.
///
/// Calls to [`tick`](Self::tick) count operations and automatically
/// commit + re-open a transaction every `batch_size` operations.
/// Call [`finish`](Self::finish) to commit the final partial batch.
pub struct BatchWriter<'a> {
    conn: &'a Connection,
    batch_size: usize,
    count: usize,
}

impl<'a> BatchWriter<'a> {
    pub fn new(conn: &'a Connection, batch_size: usize) -> Result<Self> {
        conn.execute_batch("BEGIN")?;
        Ok(Self { conn, batch_size, count: 0 })
    }

    pub fn default(conn: &'a Connection) -> Result<Self> {
        Self::new(conn, DEFAULT_BATCH_SIZE)
    }

    pub fn conn(&self) -> &Connection {
        self.conn
    }

    pub fn tick(&mut self) -> Result<()> {
        self.count += 1;
        if self.count >= self.batch_size {
            self.conn.execute_batch("COMMIT")?;
            self.conn.execute_batch("BEGIN")?;
            self.count = 0;
        }
        Ok(())
    }

    pub fn finish(self) -> Result<()> {
        self.conn.execute_batch("COMMIT")?;
        Ok(())
    }
}
