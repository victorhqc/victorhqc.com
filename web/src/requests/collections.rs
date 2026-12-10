use crate::gql::{GetCollections, get_collections};
use graphql_client::{Error as GraphQLError, GraphQLQuery, Response};
use reqwest::Error as ReqwestError;
use snafu::prelude::*;

pub async fn get_collections() -> Result<Vec<get_collections::GetCollectionsCollections>, Error> {
    let api_host = std::env::var("WEB_INTERNAL_API_HOST")
        .or_else(|_| std::env::var("WEB_API_HOST"))
        .expect("WEB_INTERNAL_API_HOST or WEB_API_HOST is required");

    let request_body = GetCollections::build_query(get_collections::Variables { max: Some(50) });

    let client = reqwest::Client::new();
    let response = client
        .post(format!("{}/graphql", api_host))
        .json(&request_body)
        .send()
        .await
        .context(RequestSnafu)?;

    let response_body: Response<get_collections::ResponseData> =
        response.json().await.context(JsonParseSnafu)?;

    if let Some(errors) = response_body.errors {
        return Err(Error::GQLErrors { errors });
    }

    if let Some(data) = response_body.data {
        return Ok(data.collections);
    }

    Err(Error::NoData)
}

#[derive(Debug, Snafu)]
pub enum Error {
    #[snafu(display("Request failed: {:?}", source))]
    Request { source: ReqwestError },

    #[snafu(display("Request Json Deserialization failed: {:?}", source))]
    JsonParse { source: ReqwestError },

    #[snafu(display("No data from Request"))]
    NoData,

    #[snafu(display("Failed to get collections: {:?}", errors))]
    GQLErrors { errors: Vec<GraphQLError> },
}
