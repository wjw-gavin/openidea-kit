# openidea-kit

简体中文 | [English](./README.md)

[OpenIDEA](https://github.com/l0ng-ai/openidea) 插件合集：用 Rust 编写，编译成在沙箱里运行的 WebAssembly 组件，以 Cargo workspace 的 monorepo 方式管理。

## 插件

| 插件 | 说明 |
| --- | --- |
| [npm&nbsp;Version&nbsp;Hover](./plugins/npm-version-hover) | 悬浮 `package.json` 中的依赖查看最新版本，效果同 VS Code，支持私有仓库 |

## 安装

从插件市场安装：打开 **Settings › Plugins › Marketplace**，搜索插件名称，安装并允许它申请的权限。

想试用改动时，在本地编译并链接：

```bash
scripts/build.sh npm-version-hover
scripts/link.sh npm-version-hover
```

然后在 OpenIDEA 里打开 **Settings › Plugins › Installed › Linked for development**，选中插件，点 **Review Permissions…**，再点 **Allow**。链接的插件直接从本仓库目录读取，每次重新编译后会自动重新加载。

### npm Version Hover：配置内网私有仓库

公网 npm 上的包不需要任何配置。如果项目的 `.npmrc` 把某个 scope 指向内网仓库（Artifactory、Nexus、Verdaccio 或镜像），例如：

```ini
@acme:registry=https://npm.acme.example/api/npm/repo/
```

需要先允许插件访问这个仓库：

1. 在 Settings 左侧目录里展开 **Plugins**，选 **npm Version Hover**（也可以在设置的搜索框里搜 *Private registry*）。
2. 把 **Private registry** 填成 `.npmrc` 里的仓库地址（也可以只填主机名，如 `npm.acme.example`），点应用。
3. 弹出对话框 “Allow npm Version Hover to connect to npm.acme.example?”，点 **Allow**。**注意默认高亮的按钮是 Deny**，直接回车或点高亮按钮都会拒绝。

没配置之前，悬浮在这类包上会提示该填哪个主机。注意：

- 只读取项目里的 `.npmrc`，不读 `~/.npmrc`（读取项目外的文件需要高风险权限），请把 registry 配置写进项目的 `.npmrc`。在那之前，只在 `~/.npmrc` 里配置的内容（某个 scope 的仓库，或者把默认 `registry` 指向镜像）插件看不到，这些包会去公网 npm 查询。打开的目录之上的 `.npmrc` 同样读不到，请打开 workspace 根目录（同时打开也可以：包作为单独项目打开、而它所在的 workspace 也开着时，workspace 的 `.npmrc` 同样生效）。
- `.npmrc` 的每一行按 npm 自己的方式读取（值后面的注释、引号、转义、`scope` 设置），并和 npm 的 `ini` 解析器、仓库选择逻辑做过对比测试。
- 从项目根目录到 `package.json` 所在目录有多个 `.npmrc` 时，离 `package.json` 近的优先（逐个键覆盖）。这是插件自己的规则，各包管理器在这里并不一致：npm 每个项目只读一个 `.npmrc`（workspace 里读根目录的），pnpm 读 workspace 的和包自己的。对 workspace 里的包，把 registry 配置都写在根目录的 `.npmrc` 里，结果就一致。不属于 workspace 的嵌套包在 npm 看来是独立项目，npm 只读它旁边的 `.npmrc`；插件仍然会套用根目录的配置。
- 不支持需要登录才能读取包信息的仓库。需要 VPN 的内网仓库，开着 VPN 时可用。
- 用环境变量配置的 registry（`${NPM_REGISTRY}`）读不了，因为插件看不到你的环境变量。这些包不会被查询，也不会改去别的仓库查。registry 的值不是普通的 `http(s)` 地址时同样如此，比如带查询参数、路径里有 `..`，或者用了 `[::1]` 以外的 IPv6 地址。主机名、端口、路径以及 `10.0.0.5` 这样的地址都没问题。
- 如果 `.npmrc` 里有插件无法按 npm 的方式解读的行，整个项目的包都不查询：`[section]` 段头、用环境变量拼出来的键名（`//host/:_authToken` 这类除外），或者 `userconfig`、`globalconfig`、`prefix`（它们让 npm 再去读另一个配置文件）。少数罕见写法也一样，比如键名里带点、值是 `null` 或加了引号的 JSON。`.npmrc` 存在但读不了时同样不查询：不是 UTF-8 文本、是指向项目外的链接，或者超过 256 KiB。
- 本地目录和压缩包形式的依赖（`..`、`lib-1.0.0.tgz`）不查询，和 `file:`、`workspace:` 一样。
- 不在已打开项目里的 `package.json` 不查询：插件是通过项目读取 `.npmrc` 的。
- 设置项一次只能填一个主机，改了以后需要重新批准。
- 只通过 HTTPS 访问仓库；`http://` 只支持本机（`localhost`）。
- Yarn 2 及以上版本把 scope 配置写在 `.yarnrc.yml` 里，插件不读这个文件；npm 和 pnpm 用的是 `.npmrc`。较新的 pnpm 还会读 `pnpm-workspace.yaml` 里的仓库配置（`registries` 或 `registry` 键），并且优先于 `.npmrc`；npm 和旧版 pnpm 不读。这个文件里有这类键时，插件无法判断该用哪个仓库，整个项目的包都不查询。请把仓库配置写在 `.npmrc` 里，所有版本的 npm 和 pnpm 都会读它。
- 仓库需要支持 `GET /<包名>/latest` 接口（npmjs 和 Artifactory 都支持）。

#### 常见问题

**填了 Private registry，悬浮还是提示插件不能访问？**
主机填了但没批准：对话框被关掉了，或者点了默认的 **Deny**。打开 **Settings › Plugins › Installed › npm Version Hover**，在 Permissions 里找到 `net:setting:privateRegistry` 这一行，下面会写着设置里现在填的主机，旁边有 **Approve** 按钮，点它即可，不用重填。

**点批准失败，或者没有 Approve 按钮？**
可选权限 `net:setting:privateRegistry` 没开。在同一个页面的 Permissions 里勾上它（安装时也可以勾），再批准主机。

**插件详情页里的 Settings 点不动，设置在哪？**
那一栏只是列出插件有哪些设置页，不是入口。设置页在 Settings 左侧目录 **Plugins › npm Version Hover**，或者在设置里搜 *Private registry*。

**悬浮时显示 “Looking up the latest version… hover again in a moment”？**
查一次仓库要几百毫秒，而 IDE 只给悬浮 50 毫秒，并且悬浮框显示后插件无法再更新它。过一两秒再悬浮一次即可。在插件启动前就已经打开的文件里，第一次悬浮会遇到这种情况，之后插件会在后台把整个文件的依赖都查好。

**私有包提示 “Couldn't look it up on … Trying again in a minute”？**
仓库没有响应。内网仓库请检查 VPN 是否开着。插件会暂停访问这个仓库一分钟，避免一直等超时拖慢其他包的悬浮；一分钟后，下次打开、切换、保存文件或悬浮时会重试。如果提示里写的是 HTTP 401 或 403，说明仓库要求登录才能读取包信息，这种仓库不支持。提示 “the registry sends the request on to” 另一个主机时也一样：仓库做了跳转，通常是跳到登录页，而插件只能访问你批准的那个主机。单个包被拒绝不影响同一仓库的其他包；连续三个不同的包被拒绝且中间没有成功的，这个仓库也会暂停一分钟，避免对每个依赖都发一次请求，这时没被查询的包会提示 “3 packages in a row failed there”。查询失败的包下次排在其他包之后，不会让它们一直等。

**提示 “Not looked up: the project sets this package's registry in a way the plugin can't read”？**
`.npmrc` 给这个包指定了仓库，但写的不是普通地址，比如用了环境变量（`@acme:registry=${ACME_REGISTRY}`）。npm 会去那个仓库查，而插件不知道它是哪个；如果改去公网 npm 查，就会把私有包的名字发出去，所以插件不查。把地址直接写进项目的 `.npmrc` 即可。如果所有包都这样提示，看上面的注意事项：`[section]` 段头、用环境变量拼出来的键名、`userconfig=` 这类行、读不了的 `.npmrc`，或者 `pnpm-workspace.yaml` 里的仓库配置，都会让整个项目不查询。

**提示 “Not looked up: this file is outside the open project”？**
插件通过项目读取 `.npmrc`，单独打开的 `package.json` 无法判断包来自哪个仓库。把它所在的目录作为项目打开即可。

**带 scope 的包提示 “Not found on registry.npmjs.org”？**
如果这是私有 scope，它的仓库多半配在 `~/.npmrc` 或者所打开目录之上的 `.npmrc` 里，这两处插件都读不到。把 `@scope:registry=…` 这一行加到项目的 `.npmrc`。

**提示 `.npmrc` 用的是 `http://`？**
插件只通过 HTTPS 访问仓库（本机的 `localhost` 除外）。如果仓库有 `https://` 地址，请改用它。

详见 [npm Version Hover 的说明](./plugins/npm-version-hover/README.md)。

## 目录结构

```
plugins/<name>/
  plugin.toml           插件清单：id、权限、贡献点
  Cargo.toml            crate（编译目标 wasm32-wasip2 的 cdylib）
  src/lib.rs            插件代码，单元测试跑在 SDK 自带的模拟宿主上
  README.md, LICENSE    会被打进插件包
  dist/plugin.wasm      编译产物（不提交）
scripts/
  build.sh [name…]              release 编译 → plugins/<name>/dist/plugin.wasm
  link.sh [--unlink] <name…>    链接到本地 IDE / 取消链接
  new.sh <name> [title]         新建一个插件
```

所有插件通过根目录 `Cargo.toml` 的 `[workspace.dependencies]` 依赖[插件 SDK](https://github.com/l0ng-ai/openidea/tree/main/sdk/rust/openidea-plugin)，版本固定在某个 OpenIDEA 发布 tag 上。

## 开发

需要先安装 [rustup](https://rustup.rs)；`rust-toolchain.toml` 会自动加上 `wasm32-wasip2` 编译目标。第一次编译要从 OpenIDEA 仓库拉取 SDK，会比较慢。

```bash
# 测试所有插件（本机运行，使用 SDK 的模拟宿主）
cargo test --workspace

# 格式化和 lint
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings

# 编译所有插件，或只编译指定的插件
scripts/build.sh

# 新建插件
scripts/new.sh my-plugin "My Plugin"
```

CI 会执行同样的步骤，最后用官方的 `openidea-plugin check` 校验每个插件。

### 发布插件

插件用发布者 `wjw-gavin` 的密钥签名。密钥存在仓库的 Actions Secret `OPENIDEA_PUBLISHER_KEY` 里（请另外离线备份一份：密钥丢了无法找回，只能换新密钥）。

1. 修改 `plugins/<name>/plugin.toml` 里的 `version`（和 `change-notes`），以及该插件 `Cargo.toml` 里的 `version`，提交并推送。
2. 打 tag 并推送：`git tag <name>-v<version> && git push origin <name>-v<version>`。
3. `Release` 工作流会测试、编译、签名、校验插件，然后发布 GitHub Release，附上 `<id>-<version>.oiplugin` 和它的 SHA-256。Release 说明里带有登记用的 `[[versions]]` 配置。
4. 把这段配置通过 PR 加到 [l0ng-ai/openidea-plugins](https://github.com/l0ng-ai/openidea-plugins) 的 `plugins/<id>.toml`。合并后一小时内出现在插件市场。

### 升级 SDK

同时修改 `Cargo.toml` 里 `openidea-plugin` 的 tag 和 `.github/workflows/ci.yml` 里的 `OPENIDEA_VERSION`，然后运行 `cargo update -p openidea-plugin`。插件 `plugin.toml` 里的 `engines.openidea` 表示它最低需要的插件 API 版本，详见[版本说明](https://github.com/l0ng-ai/openidea/blob/main/docs/en/plugins/versioning.mdx)。

## 文档

- [插件快速上手](https://github.com/l0ng-ai/openidea/blob/main/docs/zh/plugins/quickstart.mdx)
- [清单](https://github.com/l0ng-ai/openidea/blob/main/docs/zh/plugins/manifest.mdx) ·
  [权限](https://github.com/l0ng-ai/openidea/blob/main/docs/zh/plugins/capabilities.mdx) ·
  [语言功能](https://github.com/l0ng-ai/openidea/blob/main/docs/zh/plugins/guides/language-features.mdx)
- [完整 API 参考（`plugins/README.md`）](https://github.com/l0ng-ai/openidea/blob/main/plugins/README.md)

## License

[MIT](./LICENSE)
