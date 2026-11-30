# Third-party notices

Sideinstall Web is MIT licensed (see [LICENSE](LICENSE)). Its dependencies come
with their own licenses through Cargo and npm. This file covers code adapted
into this repository from other projects.

| Where | From | License | What |
|---|---|---|---|
| `crates/siw-engine/src/mdns.rs` | [barismd/BariStore](https://github.com/barismd/BariStore) `src/mdns.rs` | MIT | The pairable host's raw mDNS announcement: record layout (PTR, SRV, TXT, A in one response, cache-flush bits) and the name/record encoding |

Libraries used as dependencies, not copied, are credited in
[docs/code-architecture.md](docs/code-architecture.md) section 12. They include
jkcoxson/idevice (MIT), whose `PairableHost` runs the pairing.

## BariStore

```
MIT License

Copyright (c) 2026 BariStore contributors

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```
