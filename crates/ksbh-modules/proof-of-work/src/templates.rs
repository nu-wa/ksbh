#[derive(askama::Template)]
#[template(path = "challenge.html")]
pub struct ChallengeTemplate {
    pub inline_css: &'static str,
    pub city_js: &'static str,
    pub challenge: ::std::string::String,
    pub difficulty: usize,
    pub url: ::std::string::String,
    pub redirect_to: ::std::string::String,
}

pub fn render_challenge(
    challenge: &str,
    difficulty: usize,
    url: &str,
    redirect_to: &str,
) -> Result<::std::string::String, askama::Error> {
    let template = ChallengeTemplate {
        inline_css: include_str!("../../../ksbh-ui/static/css/pages.css"),
        city_js: include_str!("../../../ksbh-ui/static/js/city.js"),
        challenge: challenge.to_string(),
        difficulty,
        url: url.to_string(),
        redirect_to: redirect_to.to_string(),
    };
    askama::Template::render(&template)
}
