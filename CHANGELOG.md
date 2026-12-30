# Changelog
## [v0.2.1] - 2026-12-30

### Features

- **gateway:** Let routes exclude global modules with ksbh.rs/excluded-modules ([53797e4](https://forge.internal.yannis.codes/smspl/ksbh/commit/53797e48bc1ac8bee35c18a10a4834a215416507))

### Documentation

- **gateway:** Document skipping global modules on routes ([dbc612d](https://forge.internal.yannis.codes/smspl/ksbh/commit/dbc612daa7a3b78d6536c0bd5218fb9cd78bd767))
## [v0.2.0] - 2026-12-29

### Breaking changes

- Rewrite proxy with Wasm modules and Postgres storage ([319aaaa](https://forge.internal.yannis.codes/smspl/ksbh/commit/319aaaa5cb82aded4e385b6ffa8163e783a7b8eb))
new module ABI and configuration; Redis and SQLite replaced by Postgres
- **chart:** Update chart for the new runtime ([b623e8a](https://forge.internal.yannis.codes/smspl/ksbh/commit/b623e8ad1a1afbe37b237a3603bbc3cba847f424))
- Replace scripts and mise tasks with xtask ([fd312d0](https://forge.internal.yannis.codes/smspl/ksbh/commit/fd312d02bca7b93e8e8114e5a2bff8df5ddc034c))

### Features

- Handle websockets h2, and more tests ([acd5048](https://forge.internal.yannis.codes/smspl/ksbh/commit/acd5048b3d63a0a930ef81dc668c2e3da53ad956))
- Rewrite proxy with Wasm modules and Postgres storage ([319aaaa](https://forge.internal.yannis.codes/smspl/ksbh/commit/319aaaa5cb82aded4e385b6ffa8163e783a7b8eb))
- **chart:** Update chart for the new runtime ([b623e8a](https://forge.internal.yannis.codes/smspl/ksbh/commit/b623e8ad1a1afbe37b237a3603bbc3cba847f424))
- **ui:** Redesign error pages, browser check and folder listing ([3e7453e](https://forge.internal.yannis.codes/smspl/ksbh/commit/3e7453e923faf202045e3f5bef6a974c5ce19880))
- **core:** Route on regex, wildcards, weights and CORS, and add mirroring, not_found and h2c ([e0459bc](https://forge.internal.yannis.codes/smspl/ksbh/commit/e0459bc2c14cf670be24f472375a5f30d7c2dbd0))
- **kubernetes:** Add Gateway API support for HTTPRoute, GRPCRoute and BackendTLSPolicy ([67c3598](https://forge.internal.yannis.codes/smspl/ksbh/commit/67c3598a5ef7f98244046988be0918958d00ae51))
- **core:** Show the built-in error page for a module's empty error response ([47ddda7](https://forge.internal.yannis.codes/smspl/ksbh/commit/47ddda7939c5052b02378d5c413ee421beece995))
- **ui:** Redesign with serif headings, light and dark themes and text-link buttons ([d6f0f2d](https://forge.internal.yannis.codes/smspl/ksbh/commit/d6f0f2da47cee8ea41cc6a2b59b89945935375c5))
- **ci:** Publish a beta on dev and the release on main ([b9b30e8](https://forge.internal.yannis.codes/smspl/ksbh/commit/b9b30e81c4cf247685a151e9a4af83cb2e05a837))

### Bug fixes

- Bad default/mismatch with entrypoint ([ec66156](https://forge.internal.yannis.codes/smspl/ksbh/commit/ec6615694a1d5b13b96e2bf18f2c765fadf167a6))
- CI docker builds ([6002fea](https://forge.internal.yannis.codes/smspl/ksbh/commit/6002feab6dae72339aaefeadcdd691d29dd66a96))
- CI forgejo sets variables that mess up mise install ([c0b7a8a](https://forge.internal.yannis.codes/smspl/ksbh/commit/c0b7a8a153a11c7dc4a14472c8b3a560df088667))
- CI use kind runner ([e3349b7](https://forge.internal.yannis.codes/smspl/ksbh/commit/e3349b76033cdb23966120aa9c364477e21e2883))
- I love CI not being properly testable locally ([472922f](https://forge.internal.yannis.codes/smspl/ksbh/commit/472922f4a5eea0357881a2f541b32ac4bf754e92))
- Add missing weight for test ([429a7e0](https://forge.internal.yannis.codes/smspl/ksbh/commit/429a7e0454d9c5fba5164feaf4f0f8d046cd48fc))
- Mismatch between values and expected port usage ([d62cf96](https://forge.internal.yannis.codes/smspl/ksbh/commit/d62cf964f640736b1908d0ae61af2255ebdd10fb))
- Resolve static content properly by appending index.html where it makes sense ([826e2df](https://forge.internal.yannis.codes/smspl/ksbh/commit/826e2dfc2d53bb05e0a488c2fcb7ed696d1730bd))
- Wrong header for static content, and clean up charts.ksbh.rs ([7d85780](https://forge.internal.yannis.codes/smspl/ksbh/commit/7d85780d179bdbfe0c3513c57dea5c6cea34ae10))
- Add missing config for ModuleConfiguration, and handle parsing ([958c748](https://forge.internal.yannis.codes/smspl/ksbh/commit/958c748bdffdb1a9494404ac7857d4b21169f78e))
- Test ([97d785d](https://forge.internal.yannis.codes/smspl/ksbh/commit/97d785d7c50099ee74cc38edf99f2baff67e9d93))
- Bad mise tasks ([ab33c61](https://forge.internal.yannis.codes/smspl/ksbh/commit/ab33c61d5041d639cf8ca9f4509ce1b214831d5d))
- Make playwright run in docker locally, but not nested in ci, also make some jobs run in parrallel ([d90b223](https://forge.internal.yannis.codes/smspl/ksbh/commit/d90b223f01b89147bfd478d1242c12b0ccf99d9c))
- Make websockets requests, skip modules ([a3e8021](https://forge.internal.yannis.codes/smspl/ksbh/commit/a3e8021b977180b3e7adb1cc53808ede4493ec8e))
- Timing on websocket test ([3dd87e7](https://forge.internal.yannis.codes/smspl/ksbh/commit/3dd87e7cf2b151eb9f43f0d9ff186fee116893e5))
- Self redirect on http_to_https module ([49ca64b](https://forge.internal.yannis.codes/smspl/ksbh/commit/49ca64b680929d10108f08f051cc51e607ed6aa0))
- Part 3123 websocket test ([dac196b](https://forge.internal.yannis.codes/smspl/ksbh/commit/dac196b48a4143384aa0a928755eab1a8d196806))
- Clanker code ([28c5f4a](https://forge.internal.yannis.codes/smspl/ksbh/commit/28c5f4a4fdadf71c34cd0bd577153b0ebcd794a2))
- Insert svc as Host ([dea9f05](https://forge.internal.yannis.codes/smspl/ksbh/commit/dea9f0563642a0dc8820b0e916ef336f2bbb85a2))
- Cookies not being combined ([2be09b1](https://forge.internal.yannis.codes/smspl/ksbh/commit/2be09b1326098ca6f0e0ac30f5c6f6254ac84afb))
- Updated test ([bc0f0d2](https://forge.internal.yannis.codes/smspl/ksbh/commit/bc0f0d207d16ce2be8643bdcf3d46924b00943f3))
- Sscache ([faae9fa](https://forge.internal.yannis.codes/smspl/ksbh/commit/faae9fa037c3ceb3bce4c04ddd32f6b9ad717951))
- Updated test ([c1d5040](https://forge.internal.yannis.codes/smspl/ksbh/commit/c1d50404af978636dcbf02eeb77975985c0fa7fa))
- Update annotations ([2fb72db](https://forge.internal.yannis.codes/smspl/ksbh/commit/2fb72dbe69bcf2014d9821c6d2c1e1b710861b14))
- **deps:** Upgrade wasmtime to 51.0.2 ([b8c1b90](https://forge.internal.yannis.codes/smspl/ksbh/commit/b8c1b90f7be59f7960a855bc8c3056477d05dffd))
- **xtask:** Add the drill --group option ([5977f96](https://forge.internal.yannis.codes/smspl/ksbh/commit/5977f96ebd1e942ff73edc485fc052639f7b47cd))
- **kubernetes:** Stop routes staying on 503 after their Service appears ([da5c8b1](https://forge.internal.yannis.codes/smspl/ksbh/commit/da5c8b1c56915d4958d54029fede6069f7bc56f7))
- **kubernetes:** Withdraw deleted routes, Gateways, Ingresses and modules at once ([c556670](https://forge.internal.yannis.codes/smspl/ksbh/commit/c55667080ef20cece14499b5d63201d2137f3836))
- **core:** Log the user agent and stop logging an error when an HTTP/2 client disconnects ([f4a59f7](https://forge.internal.yannis.codes/smspl/ksbh/commit/f4a59f71a1997633cb77f0f4ad7aca98f962d025))
- **ui:** Stack the request steps under the diagram on phones ([2c182c9](https://forge.internal.yannis.codes/smspl/ksbh/commit/2c182c992ed5dd80f1228e644357cce0056cbc67))

### Refactoring

- Config rework ([1ef49b5](https://forge.internal.yannis.codes/smspl/ksbh/commit/1ef49b510604c1d9cb2baa4b3e591496191046b4))

### Documentation

- Rewrite docs and README ([b4e50e3](https://forge.internal.yannis.codes/smspl/ksbh/commit/b4e50e310f2d0cc4302f09eba34e056e623ba308))
- Redesign the docs site and Helm charts page ([c969fc3](https://forge.internal.yannis.codes/smspl/ksbh/commit/c969fc3c732e693b87a00a3813073a2b8dae3add))
- Document Gateway API support, not_found pages and headless Services ([47b8865](https://forge.internal.yannis.codes/smspl/ksbh/commit/47b8865b28388c2474a085f4549429e3b1a1b26e))
- Restructure the docs, redo the landing page, and add diagrams, icons and links ([89986d4](https://forge.internal.yannis.codes/smspl/ksbh/commit/89986d4a42b171cfe601a6728c36b53c1471288c))

### Tests

- Test new logic ([631b006](https://forge.internal.yannis.codes/smspl/ksbh/commit/631b00693e127147b75c0164450275b9077d3e44))
- Reach test containers from inside a CI container ([e5b0363](https://forge.internal.yannis.codes/smspl/ksbh/commit/e5b03637b814d0dcc6ec27ee3523d0a3650cd388))
- **drill:** Keep k6 from using 7 GB in the wrong-user drill ([13c92d3](https://forge.internal.yannis.codes/smspl/ksbh/commit/13c92d32714f915424686263aa38a16013617784))
- Check the committed CRD in a unit test ([8f74d28](https://forge.internal.yannis.codes/smspl/ksbh/commit/8f74d281d7bd4f0e9759442ff5d40da006813cab))
- Check parallel storage reads without measuring speed ([3a05509](https://forge.internal.yannis.codes/smspl/ksbh/commit/3a055098b94766818db50616b85a114a35196134))
- Let the e2e tests and drills use prebuilt Wasm modules ([baf274f](https://forge.internal.yannis.codes/smspl/ksbh/commit/baf274f0191e56faa13b286847abcfb48479a1f9))
- **xtask:** Add Gateway API e2e checks and the conformance lane ([1dbb7fa](https://forge.internal.yannis.codes/smspl/ksbh/commit/1dbb7fa73089d522aa97dc1f9b9d39dc1de40500))
- **xtask:** Skip HTTPRouteMultipleGateways in the conformance lane ([229ac51](https://forge.internal.yannis.codes/smspl/ksbh/commit/229ac51448fa29e3aea48e8627fbe4f37c869c25))
- **core:** Use a name that no resolver can answer in the re-lookup test ([3b9a9d4](https://forge.internal.yannis.codes/smspl/ksbh/commit/3b9a9d4b678b1d629f9225b13854861504145a0a))
- Give the Authentik database container a unique name ([4118f66](https://forge.internal.yannis.codes/smspl/ksbh/commit/4118f6646bf8bc18bc220276f1271394ea458992))

### Miscellaneous

- Add/update AGENTS.md and Cargo.lock/toml ([eeea093](https://forge.internal.yannis.codes/smspl/ksbh/commit/eeea0933b525cd042ac3dcc42b60104e6762e1cf))
- Cleanup mention of local path ([fc54af0](https://forge.internal.yannis.codes/smspl/ksbh/commit/fc54af0a5d7487deacc05d4eeae6c78fb3afac49))
- Add debug ([69cf402](https://forge.internal.yannis.codes/smspl/ksbh/commit/69cf4025736de940ee5a17bbf7c66c4e2c628071))
- Remove ai markdown ([c9f28eb](https://forge.internal.yannis.codes/smspl/ksbh/commit/c9f28eb7f84f4506af781db067567abc11e394cf))
- Rework clanker code add https protocol for upstreams ([ac71e05](https://forge.internal.yannis.codes/smspl/ksbh/commit/ac71e05c47e41c4a558060a430638ecdce2f76f3))
- Add agent notes, update gitignore and changelog config ([372ebc6](https://forge.internal.yannis.codes/smspl/ksbh/commit/372ebc6c3f6334d44482ab81fbdf31a0ba3a9064))
- Vendor patched pingora 0.9.1 ([5129961](https://forge.internal.yannis.codes/smspl/ksbh/commit/5129961eb8d5f1e113f0eeca66e80b053b80da2d))
- Replace scripts and mise tasks with xtask ([fd312d0](https://forge.internal.yannis.codes/smspl/ksbh/commit/fd312d02bca7b93e8e8114e5a2bff8df5ddc034c))
- **xtask:** Stop compiling Pingora and wasmtime into the test tool ([81b0fe6](https://forge.internal.yannis.codes/smspl/ksbh/commit/81b0fe60af1c37d5db6ac805bd0f1aefebeae681))
- Remove the unused ksbh-core workspace dependency ([3088bea](https://forge.internal.yannis.codes/smspl/ksbh/commit/3088bea683be05d8ae8184ff86024795ce4d6e82))
- **kubernetes:** Format the deletion watches ([c417177](https://forge.internal.yannis.codes/smspl/ksbh/commit/c41717736358376e609f8ee93b185110c539003c))
