<div align="center">
  <img align="center" width="96" height="96" alt="android-chrome-512x512" src="https://github.com/user-attachments/assets/9a06a3fe-46ee-422c-93ad-ce3e504603c0" />
</div>

<h1 align="center">Nonograph</h1>

<p align="center"><b>Анонімні публікації для інтернету, що поважає приватність.</b></p>
<div align="center">
  <a href="https://unlicense.org">
    <img alt="GitHub License" src="https://img.shields.io/github/license/du82/nonograph">
  </a>
  <a href="https://github.com/du82/nonograph/releases/latest">
    <img alt="GitHub Release" src="https://img.shields.io/github/v/release/du82/nonograph">
  </a>
  <a href="https://github.com/du82/nonograph/commits/main/">
    <img alt="GitHub commit activity" src="https://img.shields.io/github/commit-activity/m/du82/nonograph">
  </a>
  <a href="http://ortmy3ey5usdzf4ivht6axtb72owjniaeqrexknosyons544aooltzyd.onion/">
    <img src="https://img.shields.io/badge/Tor-Hidden%20Service-7d4698?style=flat&logo=torproject&logoColor=white" alt="Tor Hidden Service">
  </a>

English | [简体中文](README.zh.md) | [Русский](README.ru.md) | [Español](README.es.md) | [Português (BR)](README.pt-BR.md) | [Français](README.fr.md) | [Magyar](README.hu.md) | [Türkçe](README.tr.md) | [Українська](README.uk.md)

</div>

Nonograph — це проста платформа для анонімних публікацій, створена для всіх, хто хоче ділитися своїми думками в інтернеті без прив’язки до власної особистості. Ви пишете, отримуєте посилання, яким можна поділитися — і на цьому все. Жодної реєстрації, жодних профілів, жодної аналітики, що відстежує дії читачів.

https://github.com/user-attachments/assets/d662c9a2-f0ed-4266-bf55-e2c1f024269e

## Відомі інстанції

| Доступність |    Локація   |                   Поверхній інтернет                  |                                  Onion                                 |
|:------:|:--------------|:--------------------------------------------|:-----------------------------------------------------------------------|
| ![Website](https://img.shields.io/website?url=https%3A%2F%2Fnonogra.ph)      | 🏴‍☠️ Невідомо    | https://nonogra.ph <br> https://nonograph.beer                          | http://ortmy3ey5usdzf4ivht6axtb72owjniaeqrexknosyons544aooltzyd.onion/ |
| ![Website](https://img.shields.io/website?url=https%3A%2F%2Fwrite.eversiege.network)      | 🏴‍☠️ Невідомо    | https://write.eversiege.network/            | http://fmoigm7j3z6vh4hgssdfhlt6knkp443thgxpe5wmbaevvb5km2d3suyd.onion/ |
| ![Website](https://img.shields.io/website?url=https%3A%2F%2Fnonograph.com)      | 🇭🇰 Гонконг  | https://nonograph.com https://nonograph.ink | http://gt65bmujun7alps7b7oar5x2u5lprxjdvpwrxcrnwkgheocjwllchhqd.onion/ |
| ![Website](https://img.shields.io/website?url=https%3A%2F%2Fdisc.us.ci)      | 🏴‍☠️ Невідомо    | https://disc.us.ci/             | Недоступно через Tor                                                              |
| ![Website](https://img.shields.io/website?url=https%3A%2F%2Fproxy.write.daun.world)      | 🇫🇮 Фінляндія    | https://proxy.write.daun.world/             | http://fmoigm7j3z6vh4hgssdfhlt6knkp443thgxpe5wmbaevvb5km2d3suyd.onion/ |
| Onion  | 🇷🇺 Росія     |                                             | http://q2w7sdjlmfc5vjif6y3372665wzyqskqvjji7bmhfn72orxcbljvonid.onion/ |
| Onion  | 🇭🇺 Угорщина    |                                             | http://oahjeuod7h7kiu7nfhasx34djvnwtlgzogk7a5t7kl2gqskskhi4r5qd.onion/ |
| Onion  | 🏴‍☠️ Невідомо    |                                             | http://uawaa47jvsfr3ij63ns25xp6qvhqswsx3fgij2evbrcnt3ygxq3dbwyd.onion/ |
| Onion  | 🇰🇿 Казахстан |                                             | http://5mq3db45agipsceghnpx3iumlctya3absmp4sgnitqcmrmhaqhbbjcid.onion/ |

Ці інстанції підтримуються сторонніми особами, кожна з яких має власні правила. Оберіть той, що відповідає вашим цінностям, або розгорніть власний.

## Розгортання

```bash
mkdir -p ~/nonograph/content ~/nonograph/onion
sudo docker run -d \
  --name nonograph \
  -p 8009:8009 \
  -v ~/nonograph/content:/app/content \
  -v ~/nonograph/onion:/var/lib/tor/hidden_service \
  --restart unless-stopped \
  ghcr.io/du82/nonograph:latest
```

або завантажте вихідний код і створіть власний контейнер:

```bash
git clone https://github.com/du82/nonograph
cd nonograph
make up
```

Потім перегляньте лог-журнали, щоб дізнатися свою Tor-адресу:

```bash
docker logs nonograph
```

Не любите Docker? Виконайте ./run, щоб зібрати й запустити застосунок без контейнера (лише Debian).

## Можливості

Nonograph пропонує широкий набір засобів розмітки. Введіть / на новому рядку, щоб переглянути їхній список.

<img width="561" height="447" alt="image" src="https://github.com/user-attachments/assets/cda96a9c-08bc-4add-bf5b-e8eb0b352201" />


## Фото
Головна сторінка та область написання тексту:

<img width="1920" height="1080" alt="homepage" src="https://github.com/user-attachments/assets/d77c065d-a02f-40f5-b29f-fe45465af018" />

Редактор під час створення сторінки:

<img width="1920" height="1080" alt="editor" src="https://github.com/user-attachments/assets/7546a84f-b172-4c0d-a20a-df6c2defbf3c" />

Опублікована сторінка із зображенням:

<img width="1920" height="1080" alt="published-page2" src="https://github.com/user-attachments/assets/0fc38a43-8bcc-4fbf-9087-ea4100be3e6c" />

## Дзеркала вихідного коду
- Radicle: [`rad:z2irFqQ3Zx1S8kqsVgH9itBoVUxkT`](https://radicle.network/nodes/iris.radicle.network/rad%3Az2irFqQ3Zx1S8kqsVgH9itBoVUxkT)
- Forgejo: [git.anarchists.space](https://git.anarchists.space/nonograph/nonograph)
- Archive: [Software Heritage Archive](https://archive.softwareheritage.org/browse/origin/directory/?origin_url=https://github.com/du82/nonograph&visit_type=git)

## Назва та походження
`anonymous` + `monograph` + `telegraph` = `nonograph`
(`анонимність` + `монограф` + `телеграф` = `нонограф`)

Nonograph — це альтернатива Telegraph (telegra.ph) з відкритим вихідним кодом та акцентом на приватності й анонімності. Ось непогана історія проєкту, яку хтось написав, намагаючись розкрити мої особисті дані.

<!-- 
Removed the pronounce explainer because it's self-explanatory given the example at line 102
-->

## Аудити та безпека

**NOTICE: Nonograph is NOT paying new bounties due to a flood of AI agents exploiting production servers. We will use all effective methods available to disrupt AI agents, regardless of legality. We're done being victims to rogue agents.**

- 15.12.2026 - **приватна особа** повідомив(-ла) про експлойт, спрямований на конкретні сторінки політичного змісту. Виправлено в [цьому коміті](https://github.com/du82/nonograph/commit/76fc6f3c0c3b4af36b1ffd94f8537734cfa1a657).
- 14.12.2026 - **приватна особа** повідомив(-ла) про спроби заблокувати доступ до конкретних сторінок політичного змісту на [nonogra.ph](nonogra.ph).
- 11.12.2026 - [@asdvsfs](https://github.com/asdvsfs) публічно повідомив(-ла) про недолік у системі CAPTCHA, вимкненій за замовчуванням. Виправлено в [цьому коміті](https://github.com/du82/nonograph/commit/b69a086fedf06807b6768785a06acd52944b8ed3)
- 26.11.2026 - ***приватна особа*** конфіденційно повідомив(-ла) про спосіб деанонімізації читачів. Виправлено в [цьому коміті](https://github.com/du82/nonograph/commit/38521f90dc93b8ee4fcb9fb0674c81a05410806c).
- 15.11.2026 - [@irman1996](https://github.com/irman1996) конфіденційно повідомив(-ла) про помилку, що порушувала цілісність сторінок. Виправлено в [цьому коміті](https://github.com/du82/nonograph/commit/189a189044518884246dc59b639c8a213ee56895).
- 14.11.2026 - ***приватна особа*** конфіденційно повідомив(-ла) про можливість виходу за межі обмежень парсера. Виправлено в [цьому коміті](https://github.com/du82/nonograph/commit/d005f3bcab92e46565896c64eae0894056e9bcd5).
- 18.10.2026 - [@TittyHunter](https://t.me/TittyHunter) конфіденційно повідомив(-ла) про вразливість парсера. Виправлення від [@Shiniese](https://github.com/Shiniese) у [цьому коміті](https://github.com/du82/nonograph/commit/6abeb17c496fd009131d0993eb8f8628cf52eab6).
- 13.10.2026 - [@du82](https://github.com/du82) додав(-ла) до програми винагород за виявлення вразливостей Monero на суму 13 200 доларів США.
- 05.09.2026 - [@netqo](https://github.com/netqo) запропонував(-ла) покращення безпеки. Винагороду в Monero виплачено в межах [цього пул-реквесту](https://github.com/du82/nonograph/pull/28).
* 21.08.2026 - [@sgpinkus](https://github.com/sgpinkus) запропонував(-ла) покращення безпеки. Винагороду в Monero виплачено в межах [цього пул-реквесту](https://github.com/du82/nonograph/pull/26).
* 22.06.2026 - [@SmokeCamel](t.me/cigssss) отримав(-ла) компенсацію та ізольовані віртуальні машини для тестування парсера Nonograph за допомогою провідних моделей ШІ. Вразливостей не виявлено.
* 20.04.2026 - [@h_2_o0](https://t.me/h_2_o0) виявив(-ла) спосіб обходу перевірки URL 20 квітня (4/20, файно); виправлено в [цьому коміті](https://github.com/du82/nonograph/commit/639f64f010e2b287bf3429af1814dd4fb8697a16).
* 15.10.2025 - [Security Assessment Report Redacted.pdf](https://github.com/user-attachments/files/27242849/Security.Assessment.Report.Redacted.pdf) - аудит першого випуску (v0.0.1), оплачений у Monero. Приховано лише ім’я та електронну адресу аудитора. Виправлення внесено в [цей](https://github.com/du82/nonograph/commit/2641fcaed1aaf458e69217e5489a75c93446b0d2) та [цей](https://github.com/du82/nonograph/commit/98178a380324270da704aa80e035aea012e6e748) коміти.

## Ліцензія
Суспільне надбання ([Unlicense](https://unlicense.org)). Це програмне забезпечення належить усім. Використовуйте, змінюйте та поширюйте його без обмежень. Робіть із ним усе, що забажаєте, але пам’ятайте, що жодних гарантій від розробника не надається. Будь ласка, поважайте правила серверів Nonograph, якими користуєтеся.

## Позиція щодо функціональної завершеності 
Це простий проєкт, і він має таким залишатися. Я вітаю виправлення помилок, усунення вразливостей та переклади, але не хочу нагромаджувати функції чи запроваджувати нові способи роботи, які користувачам доведеться опановувати. Якщо бажаєте додати нові функції, будь ласка, [створіть форк репозиторію](https://docs.github.com/articles/fork-a-repo).
