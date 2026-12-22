//! Whether a lead wants to be woken, and for which events it still needs that.
use super::{Place, Result, Scope, Store};
use rusqlite::{OptionalExtension, TransactionBehavior, params};

#[derive(Clone, Debug)]
pub struct Waking {
    pub place: Place,
    /// None while waking is off.
    pub program: Option<String>,
    pub woken_ms: Option<i64>,
    pub note: Option<String>,
    /// Runs that can still report.
    pub open_runs: u32,
}

/// Events of the lead's runs it has neither read nor been woken for, and that
/// still wait for it.
const PENDING: &str = "SELECT e.seq, coalesce(e.at_ms,0) FROM task_events e
    JOIN run_roots rr ON rr.run=e.run
    JOIN run_leads l ON l.root_run=rr.root
    JOIN leads w ON w.id=l.lead
    JOIN runs r ON r.id=e.run
    JOIN tasks t ON t.current_run=r.id
    LEFT JOIN questions q ON q.id=e.question
    LEFT JOIN run_stalls s ON s.id=e.stall
    LEFT JOIN run_messages m ON m.id=e.message
    LEFT JOIN run_notices n ON n.id=e.notice
    LEFT JOIN run_approvals a ON a.id=e.approval
    WHERE w.id=? AND e.seen=0 AND e.seq>w.woken_seq AND CASE e.kind
      WHEN 'ask' THEN r.state='running' AND q.answer IS NULL
      WHEN 'review' THEN r.state='review'
      WHEN 'stall' THEN s.cleared_ms IS NULL
      WHEN 'limit' THEN s.cleared_ms IS NULL
      WHEN 'approval' THEN a.over_ms IS NULL AND r.state='running'
      WHEN 'notice' THEN n.read_ms IS NULL AND r.state!='closed'
      WHEN 'unread' THEN m.read_ms IS NULL AND r.state IN ('starting','running')
      ELSE 0 END
    ORDER BY e.seq";

impl Store {
    /// Turn waking on for the agent `program`, or off with None.
    pub fn set_waking(
        &mut self,
        lead: i64,
        program: Option<&str>,
        note: Option<&str>,
    ) -> Result<()> {
        self.0.execute(
            "UPDATE leads SET wake_program=?2, wake_note=?3 WHERE id=?1",
            params![lead, program, note],
        )?;
        Ok(())
    }

    pub fn waking(&self, lead: i64) -> Result<Waking> {
        Ok(self.0.query_row(
            "SELECT daemon,session,process,wake_program,woken_ms,wake_note,
                (SELECT count(*) FROM run_leads l JOIN run_roots rr ON rr.root=l.root_run
                 JOIN runs r ON r.id=rr.run
                 WHERE l.lead=leads.id AND r.state IN ('starting','running'))
             FROM leads WHERE id=?",
            [lead],
            |r| {
                Ok(Waking {
                    place: Place {
                        daemon: r.get(0)?,
                        session: r.get::<_, i64>(1)? as u64,
                        process: r.get(2)?,
                    },
                    program: r.get(3)?,
                    woken_ms: r.get(4)?,
                    note: r.get(5)?,
                    open_runs: r.get(6)?,
                })
            },
        )?)
    }

    /// The lead of this run's tree, if it wants to be woken.
    pub fn lead_to_wake(&self, run: i64) -> Result<Option<i64>> {
        Ok(self
            .0
            .query_row(
                "SELECT w.id FROM run_roots rr JOIN run_leads l ON l.root_run=rr.root
                 JOIN leads w ON w.id=l.lead
                 WHERE rr.run=? AND w.wake_program IS NOT NULL",
                [run],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// Sequence and time of each event the lead should hear of.
    pub fn pending(&self, lead: i64) -> Result<Vec<(i64, i64)>> {
        let mut stmt = self.0.prepare_cached(PENDING)?;
        let rows = stmt.query_map([lead], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Cover everything pending just before the line is typed. Returns the
    /// earlier position, or None when nothing is left to tell.
    pub fn claim_wake(&mut self, lead: i64) -> Result<Option<i64>> {
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let newest = tx
            .prepare_cached(PENDING)?
            .query_map([lead], |r| r.get::<_, i64>(0))?
            .last()
            .transpose()?;
        let Some(newest) = newest else {
            return Ok(None);
        };
        let earlier = tx
            .query_row(
                "SELECT woken_seq FROM leads WHERE id=? AND wake_program IS NOT NULL",
                [lead],
                |r| r.get(0),
            )
            .optional()?;
        if earlier.is_none() {
            return Ok(None);
        }
        tx.execute(
            "UPDATE leads SET woken_seq=?2, wake_note=NULL,
                woken_ms=CAST(unixepoch('subsec')*1000 AS INTEGER) WHERE id=?1",
            [lead, newest],
        )?;
        tx.commit()?;
        Ok(earlier)
    }

    /// The line did not arrive, so those events still need one.
    pub fn unclaim_wake(&mut self, lead: i64, earlier: i64) -> Result<()> {
        self.0.execute(
            "UPDATE leads SET woken_seq=?2, woken_ms=NULL WHERE id=?1",
            [lead, earlier],
        )?;
        Ok(())
    }

    pub fn wake_note(&mut self, lead: i64, note: &str) -> Result<()> {
        self.0.execute(
            "UPDATE leads SET wake_note=?2 WHERE id=?1 AND wake_note IS NOT ?2",
            params![lead, note],
        )?;
        Ok(())
    }

    /// The lead read everything about its runs up to an event, in one worktree,
    /// one objective or all.
    pub fn seen_until(&mut self, lead: i64, seq: i64, scope: &Scope) -> Result<()> {
        let root = scope.root.as_deref().map(super::utf8).transpose()?;
        self.0.execute(
            "UPDATE task_events SET seen=1 WHERE seen=0 AND seq<=?2
               AND run IN (SELECT rr.run FROM run_roots rr
                           JOIN run_leads l ON l.root_run=rr.root WHERE l.lead=?1)
               AND (?3 IS NULL OR task IN (SELECT id FROM tasks WHERE root=?3))
               AND (?4 IS NULL OR task IN (SELECT task FROM task_objectives WHERE objective=?4))",
            params![lead, seq, root, scope.objective],
        )?;
        Ok(())
    }

    /// The lead read these events.
    pub fn seen(&mut self, lead: i64, events: &[i64]) -> Result<()> {
        let tx = self.0.transaction()?;
        for seq in events {
            tx.execute(
                "UPDATE task_events SET seen=1 WHERE seq=?2
                   AND run IN (SELECT rr.run FROM run_roots rr
                               JOIN run_leads l ON l.root_run=rr.root WHERE l.lead=?1)",
                [lead, *seq],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Unread events of a run up to a sequence number.
    pub fn events_of_run(&self, run: i64, until: i64) -> Result<Vec<i64>> {
        let mut stmt = self
            .0
            .prepare_cached("SELECT seq FROM task_events WHERE run=? AND seq<=? AND seen=0")?;
        let rows = stmt.query_map([run, until], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The events of the stall of this kind that is open for a run.
    pub fn stall_events(&self, run: i64, kind: &str) -> Result<Vec<i64>> {
        let mut stmt = self.0.prepare_cached(
            "SELECT e.seq FROM task_events e JOIN run_stalls s ON s.id=e.stall
             WHERE s.run=? AND s.kind=? AND s.cleared_ms IS NULL",
        )?;
        let rows = stmt.query_map(params![run, kind], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}
