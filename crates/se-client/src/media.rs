//! The media libraries' operations (D231): a file listed, downloaded,
//! uploaded and deleted; and the DASD jobs on their files, a volume
//! made, checked and copied.

use std::io::Read;

use ferrite_se_api::{
    DasdCheck, DasdCopy, DasdInit, Job, ListMediaQuery, MediaFile, MediaFileQuery, OCTET_STREAM,
    Operation, operation,
};
use serde::Serialize;

use crate::{Client, Download, Error, Request, Response};

/// What an upload may write over. The SE takes an upload only with one
/// (428 without).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Precondition {
    /// No file there: `If-None-Match: *`; 412 where there is one.
    Absent,
    /// The file of this entity tag, as listed or downloaded: `If-Match`;
    /// 412 where it changed meanwhile.
    Matches(String),
}

fn op(id: &str) -> &'static Operation {
    operation(id).expect("an operation of the API's table")
}

impl Client {
    /// `listMedia`: the files of `cpc`'s library, of the shared one, or
    /// of both.
    pub fn list_media(&self, cpc: &str, query: &ListMediaQuery) -> Result<Vec<MediaFile>, Error> {
        self.send(Request::operation(op("listMedia"), &[cpc]).query(query))?
            .json()
    }

    /// `downloadMedium`: a file, read as it comes, and its `ETag`
    /// ([`Download`]). 409 `object-busy` while a DASD job writes it.
    pub fn download_medium(
        &self,
        cpc: &str,
        query: &MediaFileQuery,
    ) -> Result<Download<'_>, Error> {
        self.download(Request::operation(op("downloadMedium"), &[cpc]).query(query))
    }

    /// `uploadMedium`: `length` bytes of `body` into a file, streamed
    /// after the SE's `100 Continue` ([`upload`](Client::upload)): 201
    /// for a new file, 200 for one replaced, its new `ETag` in the
    /// answer. A refusal comes before the body: 412 where `precondition`
    /// failed, 409 `object-busy` while a DASD job holds the file, 413
    /// beyond the SE's bound.
    pub fn upload_medium(
        &self,
        cpc: &str,
        query: &MediaFileQuery,
        precondition: &Precondition,
        body: &mut dyn Read,
        length: u64,
    ) -> Result<Response, Error> {
        let request = Request::operation(op("uploadMedium"), &[cpc]).query(query);
        let request = match precondition {
            Precondition::Absent => request.header("If-None-Match", "*"),
            Precondition::Matches(etag) => request.header("If-Match", etag.clone()),
        };
        self.upload(request, OCTET_STREAM, body, length)
    }

    /// `deleteMedium`: the file of entity tag `etag` (`If-Match`); 204.
    pub fn delete_medium(
        &self,
        cpc: &str,
        query: &MediaFileQuery,
        etag: &str,
    ) -> Result<Response, Error> {
        self.send(
            Request::operation(op("deleteMedium"), &[cpc])
                .query(query)
                .header("If-Match", etag),
        )
    }

    /// `newDasd`: a new volume, made by the job that the SE answers with
    /// (202).
    pub fn new_dasd(&self, cpc: &str, init: &DasdInit) -> Result<Job, Error> {
        self.job("newDasd", cpc, init)
    }

    /// `checkDasd`: a volume checked, or repaired, by a job (202); its
    /// result a `DasdCheckResult`.
    pub fn check_dasd(&self, cpc: &str, check: &DasdCheck) -> Result<Job, Error> {
        self.job("checkDasd", cpc, check)
    }

    /// `copyDasd`: a volume copied by a job (202).
    pub fn copy_dasd(&self, cpc: &str, copy: &DasdCopy) -> Result<Job, Error> {
        self.job("copyDasd", cpc, copy)
    }

    fn job(&self, id: &str, cpc: &str, body: &impl Serialize) -> Result<Job, Error> {
        self.send(Request::operation(op(id), &[cpc]).json(body)?)?
            .json()
    }
}
