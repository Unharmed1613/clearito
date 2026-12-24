//! Removes everything whose time is over. Runs at the start and every hour.

use clearito_wire::{AccountId, DeviceId, deletion_time};
use rusqlite::TransactionBehavior;

use crate::db::{DbError, empty_wal};
use crate::{App, days};

impl App {
    pub fn clean_up(&self) -> Result<(), DbError> {
        let now = self.now();
        self.memory().forget_expired(now);
        self.delete_unused_accounts(now)?;

        // The accounts stay locked, so that no device appears while its queue is checked.
        let accounts = self.accounts();
        accounts.execute("DELETE FROM deleted_accounts WHERE until <= ?1", [now])?;
        let settings = self.settings();
        let lapsed = now - days(settings.wait_days) - days(settings.wait_valid_days);
        accounts.execute(
            "UPDATE accounts SET wait_started = NULL WHERE wait_started <= ?1",
            [lapsed],
        )?;
        {
            let queue = self.queue();
            queue.execute("DELETE FROM packages WHERE expires <= ?1", [now])?;
            queue.execute("DELETE FROM queue WHERE expires <= ?1", [now])?;
            queue.execute(
                "UPDATE addresses SET previous_hash = NULL, previous_until = NULL
                 WHERE previous_until <= ?1",
                [now],
            )?;
        }
        self.delete_queues(&self.devices_without_account(&accounts)?)?;
        empty_wal(&accounts)?;
        empty_wal(&self.queue())
    }

    fn delete_unused_accounts(&self, now: i64) -> Result<(), DbError> {
        let mut db = self.accounts();
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let unused: Vec<AccountId> = {
            let mut query = tx.prepare("SELECT account, last_used_month FROM accounts")?;
            let rows = query.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
            let rows = rows.collect::<Result<Vec<(AccountId, u32)>, _>>()?;
            let is_due = |(account, month)| (now >= deletion_time(month)).then_some(account);
            rows.into_iter().filter_map(is_due).collect()
        };
        let mut devices = Vec::new();
        for account in &unused {
            devices.extend(self.delete_row(&tx, account)?);
        }
        tx.commit()?;
        if !devices.is_empty() {
            self.purge(&db, &devices);
        }
        Ok(())
    }

    /// Left over when the server died between the two files.
    fn devices_without_account(
        &self,
        accounts: &rusqlite::Connection,
    ) -> Result<Vec<DeviceId>, DbError> {
        let queue = self.queue();
        let mut query = queue.prepare(
            "SELECT device FROM packages UNION SELECT device FROM queue
             UNION SELECT device FROM addresses",
        )?;
        let mut exists = accounts.prepare("SELECT 1 FROM devices WHERE device = ?1")?;
        let mut gone = Vec::new();
        for device in query.query_map([], |r| r.get(0))? {
            let device: DeviceId = device?;
            if !exists.exists([device])? {
                gone.push(device);
            }
        }
        Ok(gone)
    }
}
