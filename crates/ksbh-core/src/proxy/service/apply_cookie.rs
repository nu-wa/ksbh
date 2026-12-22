use http::{HeaderValue, header::SET_COOKIE};

use crate::{
    cookies::ProxyCookie,
    proxy::{ProxyContext, error::ProxyError},
};

impl super::ProxyService {
    pub(super) fn apply_cookie(
        &self,
        ctx: &ProxyContext,
        response: &mut pingora::http::ResponseHeader,
    ) -> Result<(), ProxyError> {
        // A backend never gets to set the session cookie, whether or not KSBH sets one now.
        let ksbh_cookie_name = self.config.sessions.cookie.name.as_str();
        let is_session_cookie = |value: &HeaderValue| {
            value
                .to_str()
                .ok()
                .and_then(|raw| cookie::Cookie::parse(raw).ok())
                .is_some_and(|cookie| cookie.name() == ksbh_cookie_name)
        };
        if response
            .headers
            .get_all(SET_COOKIE)
            .iter()
            .any(is_session_cookie)
        {
            let kept = response
                .headers
                .get_all(SET_COOKIE)
                .iter()
                .filter(|value| !is_session_cookie(value))
                .cloned()
                .collect::<Vec<_>>();
            response.remove_header(&SET_COOKIE);
            for value in kept {
                response.append_header(SET_COOKIE, value)?;
            }
        }

        if !ctx.reissue_cookie {
            return Ok(());
        }

        // A cookie is sealed against the requested host. A request that was refused before its
        // host was known gets none.
        let Some(request) = &ctx.request else {
            return Ok(());
        };

        let cookie = ProxyCookie::new(ctx.session_id, &self.config.sessions.cookie)?;

        let cookie_value = HeaderValue::from_str(
            cookie
                .to_cookie_header(&self.config.sessions.cookie, request.host())?
                .as_str(),
        )
        .map_err(|err| ProxyError::InternalError(err.to_string()))?;

        response.append_header(SET_COOKIE, cookie_value)?;

        Ok(())
    }
}
