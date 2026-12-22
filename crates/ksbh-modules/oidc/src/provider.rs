use openidconnect::{
    AuthorizationCode, ClientId, ClientSecret, CsrfToken, IssuerUrl, Nonce, OAuth2TokenResponse,
    PkceCodeChallenge, PkceCodeVerifier, RedirectUrl, RefreshToken, Scope,
    core::{CoreAuthenticationFlow, CoreClient, CoreJsonWebKeySet, CoreProviderMetadata},
};

use ksbh_modules_sdk::{Header, Method, http as wit_http, storage};

use crate::session::Flow;

/// Also how long it takes to notice that the provider rotated its signing keys.
const METADATA_TTL_MILLIS: u64 = 60 * 60 * 1_000;

pub struct OidcConfig<'a> {
    pub issuer_url: &'a str,
    pub client_id: &'a str,
    pub client_secret: &'a str,
}

type OidcClient = openidconnect::Client<
    openidconnect::EmptyAdditionalClaims,
    openidconnect::core::CoreAuthDisplay,
    openidconnect::core::CoreGenderClaim,
    openidconnect::core::CoreJweContentEncryptionAlgorithm,
    openidconnect::core::CoreJsonWebKey,
    openidconnect::core::CoreAuthPrompt,
    openidconnect::StandardErrorResponse<openidconnect::core::CoreErrorResponseType>,
    openidconnect::StandardTokenResponse<
        openidconnect::IdTokenFields<
            openidconnect::EmptyAdditionalClaims,
            openidconnect::EmptyExtraTokenFields,
            openidconnect::core::CoreGenderClaim,
            openidconnect::core::CoreJweContentEncryptionAlgorithm,
            openidconnect::core::CoreJwsSigningAlgorithm,
        >,
        openidconnect::core::CoreTokenType,
    >,
    openidconnect::StandardTokenIntrospectionResponse<
        openidconnect::EmptyExtraTokenFields,
        openidconnect::core::CoreTokenType,
    >,
    openidconnect::core::CoreRevocableToken,
    openidconnect::StandardErrorResponse<openidconnect::RevocationErrorResponseType>,
    openidconnect::EndpointSet,
    openidconnect::EndpointNotSet,
    openidconnect::EndpointNotSet,
    openidconnect::EndpointNotSet,
    openidconnect::EndpointMaybeSet,
    openidconnect::EndpointMaybeSet,
>;

/// Carries OpenID requests through the host `http.fetch` import.
/// The host does not follow redirects and enforces its own limits.
pub fn fetch_http(
    request: openidconnect::HttpRequest,
) -> Result<openidconnect::HttpResponse, ::std::io::Error> {
    let method = match *request.method() {
        http::Method::GET => Method::Get,
        http::Method::POST => Method::Post,
        _ => return Err(::std::io::Error::other("unsupported outbound method")),
    };

    let headers: Vec<Header> = request
        .headers()
        .iter()
        .map(|(name, value)| Header {
            name: name.as_str().to_string(),
            value: value.as_bytes().to_vec(),
        })
        .collect();

    let body = Some(request.body().clone()).filter(|body| !body.is_empty());
    let url = request.uri().to_string();

    let response = wit_http::fetch(&method, &url, &headers, body.as_deref())
        .map_err(|error| ::std::io::Error::other(format!("outbound request failed: {error:?}")))?;

    let mut builder = http::response::Builder::new().status(response.status);
    for header in response.headers {
        builder = builder.header(header.name, header.value);
    }

    builder
        .body(response.body)
        .map_err(|error| ::std::io::Error::other(error.to_string()))
}

/// Returns provider metadata from the shared cache, or discovers it and caches it for an hour.
/// The signing keys are cached next to the metadata: serializing the metadata leaves them out.
fn provider_metadata(issuer_url: &str) -> anyhow::Result<CoreProviderMetadata> {
    let key = format!("metadata:{issuer_url}");

    if let Some(bytes) = storage::shared_get(&key)
        .map_err(|error| anyhow::anyhow!("metadata cache read failed: {error:?}"))?
        && let Ok((metadata, keys)) =
            serde_json::from_slice::<(CoreProviderMetadata, CoreJsonWebKeySet)>(&bytes)
    {
        return Ok(metadata.set_jwks(keys));
    }

    let issuer = IssuerUrl::new(issuer_url.to_string())?;
    let metadata = CoreProviderMetadata::discover(&issuer, &fetch_http)?;
    let bytes = serde_json::to_vec(&(&metadata, metadata.jwks()))?;

    storage::shared_set(&key, &bytes, Some(METADATA_TTL_MILLIS))
        .map_err(|error| anyhow::anyhow!("metadata cache write failed: {error:?}"))?;

    Ok(metadata)
}

fn oidc_client(config: &OidcConfig<'_>, redirect_url: &str) -> anyhow::Result<OidcClient> {
    let metadata = provider_metadata(config.issuer_url)?;

    let client = CoreClient::from_provider_metadata(
        metadata,
        ClientId::new(config.client_id.to_string()),
        Some(ClientSecret::new(config.client_secret.to_string())),
    )
    .set_redirect_uri(RedirectUrl::new(redirect_url.to_string())?);

    Ok(client)
}

/// Builds the provider login URL and the flow state to store until the callback.
pub fn start(
    config: &OidcConfig<'_>,
    redirect_url: &str,
    redirect_to: &str,
    now: u64,
    offline_access: bool,
) -> anyhow::Result<(String, Flow)> {
    let client = oidc_client(config, redirect_url)?;
    let (pkce_challenge, pkce_verifier) = PkceCodeChallenge::new_random_sha256();

    let mut authorize = client.authorize_url(
        CoreAuthenticationFlow::AuthorizationCode,
        CsrfToken::new_random,
        Nonce::new_random,
    );
    if offline_access {
        // Without this scope a provider does not hand out a refresh token.
        authorize = authorize.add_scope(Scope::new("offline_access".to_string()));
    }
    let (auth_url, csrf_token, nonce) = authorize.set_pkce_challenge(pkce_challenge).url();

    let flow = Flow {
        nonce: nonce.secret().to_string(),
        pkce_verifier: pkce_verifier.into_secret(),
        redirect_to: redirect_to.to_string(),
        csrf_token: csrf_token.secret().to_string(),
        time: now,
    };

    Ok((auth_url.to_string(), flow))
}

/// Exchanges the callback code and verifies the ID token. Returns the refresh token, if any.
pub fn exchange_code(
    config: &OidcConfig<'_>,
    redirect_url: &str,
    code: &str,
    flow: &Flow,
) -> anyhow::Result<Option<String>> {
    let client = oidc_client(config, redirect_url)?;

    let response = client
        .exchange_code(AuthorizationCode::new(code.to_string()))?
        .set_pkce_verifier(PkceCodeVerifier::new(flow.pkce_verifier.clone()))
        .request(&fetch_http)?;

    let id_token = response
        .extra_fields()
        .id_token()
        .ok_or_else(|| anyhow::anyhow!("token response has no ID token"))?;

    id_token.claims(&client.id_token_verifier(), &Nonce::new(flow.nonce.clone()))?;

    Ok(response
        .refresh_token()
        .map(|token| token.secret().to_string()))
}

/// Refreshes the session. Keeps the old refresh token when the provider does not rotate it.
pub fn refresh(
    config: &OidcConfig<'_>,
    redirect_url: &str,
    refresh_token: &str,
) -> anyhow::Result<Option<String>> {
    let client = oidc_client(config, redirect_url)?;

    let response = client
        .exchange_refresh_token(&RefreshToken::new(refresh_token.to_string()))?
        .request(&fetch_http)?;

    let new_refresh_token = response
        .refresh_token()
        .map(|token| token.secret().to_string())
        .unwrap_or_else(|| refresh_token.to_string());

    Ok(Some(new_refresh_token))
}
