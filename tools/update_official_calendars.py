# SPDX-License-Identifier: BSD-3-Clause
"""Rebuild fixtures/official_calendars.json from official sources.

Usage: python tools/update_official_calendars.py

Run it about once a year, or when a government changes a holiday. Then read
`git diff fixtures` and run `cargo test`, which compares every calendar with it.

Some sources list holidays. Others are histories of a published rate, and a
weekday without a rate is then a closed day. Documents that cannot be read by a
program are copied into TRANSCRIBED by hand; docs/SOURCES.md links to them.
"""

import csv
import datetime
import io
import json
import pathlib
import re
import urllib.request
from concurrent.futures import ThreadPoolExecutor

Date = datetime.date
OUT = pathlib.Path(__file__).resolve().parent.parent / "fixtures/official_calendars.json"
TODAY = Date.today()

NYFED = "https://markets.newyorkfed.org/api/rates/{}/search.json?startDate={}&endDate={}"
TREASURY = (
    "https://home.treasury.gov/resource-center/data-chart-center/interest-rates/"
    "daily-treasury-rates.csv/{0}/all?type=daily_treasury_yield_curve"
    "&field_tdr_date_value={0}&page&_format=csv"
)
DEUTSCHE_BOERSE = (
    "https://www.cashmarket.deutsche-boerse.com/cash-en/trading/"
    "trading-calendar-and-trading-hours/trading-calendar"
)

# Days on which a source and the market it describes disagree.
GAP = "no rate in the source, although it was a business day"
EXCEPTIONS = {
    "CH": dict.fromkeys(("2011-09-27", "2012-10-31", "2016-06-01"), GAP),
    "NYSE": dict.fromkeys(("1991-03-01", "1997-01-31", "1997-11-26", "1999-12-31"), GAP)
    | {"2004-06-11": "a value in the source, although the exchange was closed"},
    "US-GOVT": {
        "1994-04-27": "President Nixon's funeral: no yields, but payments settled",
        "2001-09-11": "terrorist attack: no yields, but payments settled",
        "2001-09-12": "terrorist attack: no yields, but payments settled",
        "2010-10-11": "Columbus Day: yields published, although the market was closed",
    },
}

XETRA = {
    2010: "0101 0402 0405 1224 1231", 2011: "0422 0425 1226",
    2012: "0406 0409 0501 1224 1225 1226 1231", 2013: "0101 0329 0401 0501 1224 1225 1226 1231",
    2014: "0101 0418 0421 0501 1003 1224 1225 1226 1231",
    2015: "0101 0403 0406 0501 0525 1224 1225 1231", 2016: "0101 0325 0328 0516 1003 1226",
    2017: "0414 0417 0501 0605 1003 1031 1225 1226",
    2018: "0101 0330 0402 0501 0521 1003 1224 1225 1226 1231",
    2019: "0101 0419 0422 0501 0610 1003 1224 1225 1226 1231",
    2020: "0101 0410 0413 0501 0601 1224 1225 1231", 2021: "0101 0402 0405 0524 1224 1231",
    2022: "0415 0418 1226", 2023: "0407 0410 0501 1225 1226",
    2024: "0101 0329 0401 0501 1224 1225 1226 1231",
    2025: "0101 0418 0421 0501 1224 1225 1226 1231", 2026: "0101 0403 0406 0501 1224 1225 1231",
    2027: "0101 0326 0329 1224 1231",
}
EUREX = {
    2012: "0406 0409 0501 1224 1225 1226 1231",
    2013: "0101 0329 0401 0501 1224 1225 1226 1231",
    2014: "0101 0418 0421 0501 1224 1225 1226 1231",
    2015: "0101 0403 0406 0501 0525 1224 1225 1231",
    2016: "0101 0325 0328 1226",
    2017: "0414 0417 0501 1225 1226",
    2018: "0101 0330 0402 0501 1224 1225 1226 1231",
    2019: "0101 0419 0422 0501 1224 1225 1226 1231",
    2020: "0101 0410 0413 0501 1224 1225 1231",
    2021: "0101 0402 0405 1224 1231",
    2022: "0415 0418 1226",
    2023: "0407 0410 0501 1225 1226",
    2024: "0101 0329 0401 0501 1224 1225 1226 1231",
    2025: "0101 0418 0421 0501 1224 1225 1226 1231",
    2026: "0101 0403 0406 0501 1224 1225 1231",
    2027: "0101 0326 0329 1224 1231",
}
TRANSCRIBED = [
    ("XETRA", DEUTSCHE_BOERSE, XETRA),
    ("FRANKFURT", DEUTSCHE_BOERSE, XETRA),
    ("EUREX", "https://www.eurex.com/ex-en/trade/trading-calendar/trading-calendar-archive", EUREX),
    # The leaflet defines business days; these dates were worked out from it.
    ("DE", "https://www.bundesbank.de/resource/blob/671010/004a37865a3c96af7ddc08e057c3833d/"
           "472B63F073F071307366337C94F8C870/zv-merkblatt-feiertage-data.pdf",
     {2025: "0101 0418 0421 0501 0529 0609 1003 1224 1225 1226 1231",
      2026: "0101 0403 0406 0501 0514 0525 1224 1225 1231"}),
    ("PARIS", "https://www.euronext.com/en/trading/trading-hours-holidays",
     {2026: "0101 0403 0406 0501 1225", 2027: "0101 0326 0329"}),
    ("PARIS", "https://www.euronext.com/sites/default/files/2020-11/"
              "241120_Euronext_Holiday%20Calendar%202021.pdf", {2021: "0101 0402 0405"}),
    ("PARIS", "https://www.euronext.com/en/media/2555/download",
     {2020: "0101 0410 0413 0501 1225"}),
    ("US-FED", "https://www.federalreserve.gov/aboutthefed/k8.htm", {
        2026: "0101 0119 0216 0525 0619 0907 1012 1111 1126 1225",
        2027: "0101 0118 0215 0531 0705 0906 1011 1111 1125",
        2028: "0117 0221 0529 0619 0704 0904 1009 1123 1225",
        2029: "0101 0115 0219 0528 0619 0704 0903 1008 1112 1122 1225",
        2030: "0101 0121 0218 0527 0619 0704 0902 1014 1111 1128 1225"}),
    ("US", "https://www.opm.gov/policy-data-oversight/pay-leave/federal-holidays/", {
        2012: "0102 0116 0220 0528 0704 0903 1008 1112 1122 1225",
        2013: "0101 0121 0218 0527 0704 0902 1014 1111 1128 1225",
        2014: "0101 0120 0217 0526 0704 0901 1013 1111 1127 1225",
        2015: "0101 0119 0216 0525 0703 0907 1012 1111 1126 1225",
        2016: "0101 0118 0215 0530 0704 0905 1010 1111 1124 1226",
        2017: "0102 0116 0220 0529 0704 0904 1009 1110 1123 1225",
        2018: "0101 0115 0219 0528 0704 0903 1008 1112 1122 1225",
        2019: "0101 0121 0218 0527 0704 0902 1014 1111 1128 1225",
        2020: "0101 0120 0217 0525 0703 0907 1012 1111 1126 1225",
        2021: "0101 0118 0215 0531 0618 0705 0906 1011 1111 1125 1224 1231",
        2022: "0117 0221 0530 0620 0704 0905 1010 1111 1124 1226",
        2023: "0102 0116 0220 0529 0619 0704 0904 1009 1110 1123 1225",
        2024: "0101 0115 0219 0527 0619 0704 0902 1014 1111 1128 1225",
        2025: "0101 0120 0217 0526 0619 0704 0901 1013 1111 1127 1225",
        2026: "0101 0119 0216 0525 0619 0703 0907 1012 1111 1126 1225",
        2027: "0101 0118 0215 0531 0618 0705 0906 1011 1111 1125 1224 1231",
        2028: "0117 0221 0529 0619 0704 0904 1009 1110 1123 1225",
        2029: "0101 0115 0219 0528 0619 0704 0903 1008 1112 1122 1225",
    }),
    ("US-GOVT", "https://www.sifma.org/resources/general/holiday-schedule",
     {2026: "0101 0119 0216 0525 0619 0703 0907 1012 1111 1126 1225"}),
    # The page prints 5 July for Independence Day in 2028 and 2029. Its note on
    # early closing the day before, 3 July, shows that 4 July is meant.
    ("NYSE", "https://www.nyse.com/trade/hours-calendars", {
        2027: "0101 0118 0215 0326 0531 0618 0705 0906 1125 1224",
        2028: "0117 0221 0414 0529 0619 0704 0904 1123 1225",
        2029: "0101 0115 0219 0330 0528 0619 0704 0903 1122 1225"}),
    ("TSX", "https://www.tsx.com/en/trading/calendars-and-trading-hours/calendar", {
        2026: "0101 0216 0403 0518 0701 0803 0907 1012 1225 1228",
        2027: "0101 0215 0326 0524 0701 0802 0906 1011 1227 1228"}),
]


def download(url, encoding="utf-8-sig"):
    """Read a page as text."""
    request = urllib.request.Request(url, headers={"User-Agent": "Mozilla/5.0 (calendar check)"})
    with urllib.request.urlopen(request, timeout=60) as reply:
        return reply.read().decode(encoding)


def rows(text):
    """Lines of a CSV file as dictionaries."""
    return csv.DictReader(io.StringIO(text))


def weekdays(start, end):
    """Every Monday to Friday between two dates."""
    days = (start + datetime.timedelta(i) for i in range((end - start).days + 1))
    return [d for d in days if d.weekday() < 5]


def entry(calendar, source, start, end, closed):
    """One comparison, leaving out known exceptions and weekends."""
    exceptions = {d: why for d, why in EXCEPTIONS.get(calendar, {}).items()
                  if start.isoformat() <= d <= end.isoformat()}
    years = {str(y): [] for y in range(start.year, end.year + 1)}
    for d in weekdays(start, end):
        if d in closed and d.isoformat() not in exceptions:
            years[str(d.year)].append(f"{d:%m%d}")
    return {"calendar": calendar, "source": source, "from": start.isoformat(),
            "to": end.isoformat(), "exceptions": exceptions,
            "closed": {y: " ".join(days) for y, days in years.items()}}


def from_rates(calendar, source, published, start=None, end=None):
    """A comparison with the days on which a rate was published."""
    start, end = start or min(published), end or max(published)
    return entry(calendar, source, start, end, set(weekdays(start, end)) - published)


def new_york_fed(calendar, rate, start):
    """SOFR, or the federal funds rate of the Reserve Banks."""
    url = NYFED.format(rate, start, TODAY)
    days = {Date.fromisoformat(r["effectiveDate"]) for r in json.loads(download(url))["refRates"]}
    return from_rates(calendar, url.split("?")[0], days)


def estr():
    """European Central Bank: euro short-term rate."""
    url = "https://data-api.ecb.europa.eu/service/data/EST/B.EU000A2X2A25.WT?format=csvdata"
    days = {Date.fromisoformat(r["TIME_PERIOD"]) for r in rows(download(url)) if r["OBS_VALUE"]}
    return from_rates("TARGET", url, days)


def sonia():
    """Bank of England: SONIA."""
    url = ("https://www.bankofengland.co.uk/boeapps/database/_iadb-fromshowcolumns.asp?csv.x=yes"
           f"&Datefrom=01/Jan/1998&Dateto={TODAY:%d/%b/%Y}&SeriesCodes=IUDSOIA"
           "&CSVF=TN&UsingCodes=Y&VPD=Y&VFD=N")
    days = {datetime.datetime.strptime(r["DATE"], "%d %b %Y").date()
            for r in rows(download(url)) if r["IUDSOIA"].strip()}
    return from_rates("UK", url.split("?")[0] + "?SeriesCodes=IUDSOIA", days)


def corra():
    """Bank of Canada: CORRA. The first months of the series have gaps."""
    url = "https://www.bankofcanada.ca/valet/observations/AVG.INTWO/csv?start_date=1997-01-01"
    found = re.findall(r'^"(\d{4}-\d\d-\d\d)","[-\d.]+"', download(url), re.M)
    return from_rates("CA", url, {Date.fromisoformat(d) for d in found}, Date(1998, 5, 1))


def saron():
    """Swiss National Bank: SARON."""
    url = ("https://data.snb.ch/api/cube/snbgwdzid/data/csv/en"
           f"?fromDate=2009-08-24&toDate={TODAY}")
    found = re.findall(r'"(\d{4}-\d\d-\d\d)";"SARON";"[-\d.]+"', download(url))
    return from_rates("CH", url.split("?")[0], {Date.fromisoformat(d) for d in found})


def tona():
    """Bank of Japan: uncollateralized overnight call rate."""
    url = ("https://www.stat-search.boj.or.jp/api/v1/getDataCode?format=csv&lang=en&db=FM01"
           f"&startDate=199801&endDate={TODAY:%Y%m}&code=STRDCLUCON")
    days = {datetime.datetime.strptime(r[6], "%Y%m%d").date()
            for r in csv.reader(io.StringIO(download(url)))
            if r and r[0] == "STRDCLUCON" and r[7] != "null"}
    return from_rates("JP", url, days)


def treasury():
    """US Treasury: daily par yields."""
    years = range(1990, TODAY.year + 1)
    with ThreadPoolExecutor(6) as pool:
        texts = pool.map(lambda y: download(TREASURY.format(y)), years)
        days = {datetime.datetime.strptime(r["Date"], "%m/%d/%Y").date()
                for text in texts for r in rows(text)}
    return from_rates("US-GOVT", TREASURY.format(TODAY.year), days)


def vix():
    """Cboe: VIX, which kept the hours of the stock exchange until 2022."""
    url = "https://cdn.cboe.com/api/global/us_indices/daily_prices/VIX_History.csv"
    days = {datetime.datetime.strptime(r["DATE"], "%m/%d/%Y").date() for r in rows(download(url))}
    return from_rates("NYSE", url, days, end=Date(2021, 12, 31))


def britain():
    """UK government: bank holidays in England and Wales."""
    url = "https://www.gov.uk/bank-holidays.json"
    events = json.loads(download(url))["england-and-wales"]["events"]
    days = {Date.fromisoformat(e["date"]) for e in events}
    return entry("UK", url, Date(min(days).year, 1, 1), Date(max(days).year, 12, 31), days)


def france():
    """French government: public holidays in metropolitan France."""
    url = "https://calendrier.api.gouv.fr/jours-feries/metropole.json"
    days = {Date.fromisoformat(d) for d in json.loads(download(url))}
    return entry("FR", url, Date(min(days).year, 1, 1), Date(max(days).year, 12, 31), days)


def japan():
    """Cabinet Office: national holidays. Banks also close from 31 December to 3 January."""
    url = "https://www8.cao.go.jp/chosei/shukujitsu/syukujitsu.csv"
    found = re.findall(r"^(\d+)/(\d+)/(\d+),", download(url, "cp932"), re.M)
    days = {Date(*map(int, d)) for d in found}
    first, last = min(days).year, max(days).year
    days |= {Date(y, m, d) for y in range(first, last + 1)
             for m, d in ((1, 1), (1, 2), (1, 3), (12, 31))}
    return entry("JP", url, Date(first, 1, 1), Date(last, 12, 31), days)


def transcribed(calendar, source, years):
    """Lists copied by hand, one entry for each run of years."""
    result, run = [], []
    for y in sorted(years):
        run.append(y)
        if y + 1 not in years:
            closed = {Date(z, int(d[:2]), int(d[2:])) for z in run for d in years[z].split()}
            result.append(entry(calendar, source, Date(run[0], 1, 1), Date(y, 12, 31), closed))
            run = []
    return result


def main():
    """Download everything and write the fixture."""
    jobs = [
        estr, sonia, corra, saron, tona, treasury, vix, britain, france, japan,
        lambda: new_york_fed("US-SOFR", "secured/sofr", "2018-04-02"),
        lambda: new_york_fed("US-FED", "unsecured/effr", "2000-07-03"),
    ]
    with ThreadPoolExecutor(len(jobs)) as pool:
        entries = [job.result() for job in [pool.submit(job) for job in jobs]]
    for item in TRANSCRIBED:
        entries += transcribed(*item)
    entries.sort(key=lambda e: (e["calendar"], e["source"], e["from"]))
    data = {"script": "tools/update_official_calendars.py", "retrieved": TODAY.isoformat(),
            "note": "Weekdays on which each calendar is closed, as MMDD", "data": entries}
    OUT.write_text(json.dumps(data, indent=1, ensure_ascii=False) + "\n")
    for e in entries:
        print(f"{e['calendar']:9} {e['from']} to {e['to']}  {e['source'][:70]}")


if __name__ == "__main__":
    main()
