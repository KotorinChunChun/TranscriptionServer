use super::Store;
use anyhow::Result;
use rusqlite::params;
use serde_json::{Value, json};

#[derive(Default)]
pub(crate) struct HistoryFilter<'a> {
    pub client: Option<&'a str>,
    pub states: &'a [&'a str],
    pub start: Option<String>,
    pub end: Option<String>,
    pub upper: Option<(&'a str, &'a str)>,
    pub before: Option<(&'a str, &'a str)>,
}

fn key(job: &Value) -> String {
    format!(
        "{}|{}",
        job["createdAt"].as_str().unwrap_or_default(),
        job["id"].as_str().unwrap_or_default()
    )
}

impl Store {
    pub(crate) fn history_page(&self, q: &HistoryFilter<'_>) -> Result<Value> {
        const FILTER: &str = " FROM job_index i WHERE (?1 IS NULL OR i.client_id=?1)
          AND (?2 IS NULL OR i.status IN (?2,?3,?4))
          AND (?5 IS NULL OR i.created_at>=?5) AND (?6 IS NULL OR i.created_at<?6)
          AND (?7 IS NULL OR (i.created_at,i.id)<=(?7,?8))";
        let db = self.db.lock().unwrap();
        let (upper_time, upper_id) = q.upper.unzip();
        let (before_time, before_id) = q.before.unzip();
        let values = params![
            q.client,
            q.states.first(),
            q.states.get(1),
            q.states.get(2),
            q.start,
            q.end,
            upper_time,
            upper_id,
            before_time,
            before_id
        ];
        let (total, offset): (usize, usize) = db.query_row(
            &format!(
                "SELECT COUNT(*),COUNT(*) FILTER (WHERE (i.created_at,i.id)>=(?9,?10)){FILTER}"
            ),
            values,
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        // 本文を読み取るのは対象ページの最大25件だけ。
        let jobs = Self::query_jobs(
            &db,
            &format!(
                "SELECT (SELECT j.payload FROM jobs j WHERE j.id=i.id){FILTER}
              AND (?9 IS NULL OR (i.created_at,i.id)<(?9,?10)){} LIMIT 25",
                Self::ORDER
            ),
            values,
        )?;
        let upper = q
            .upper
            .map(|(t, id)| format!("{t}|{id}"))
            .or_else(|| jobs.first().map(key));
        let next = jobs.last().filter(|_| offset + jobs.len() < total).map(key);
        Ok(json!({"jobs":jobs,"total":total,"offset":offset,"upper":upper,"next":next}))
    }
}
