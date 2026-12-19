"""Recompute the numeric answer keys using read-only queries on frozen CSV inputs."""
import csv
from contextlib import closing
import json
import sqlite3

from history_run import HERE
from work_grade import same_value


TABLES = {
    "penguins": ("penguins/penguins.csv", "species,island,len REAL,dep REAL,flipper REAL,mass REAL,sex,year INT"),
    "quakes": ("quakes/catalogue.csv", "id,time,lat REAL,lon REAL,depth REAL,mag REAL,kind,place"),
    "store": ("store/orders.csv", "id,day,channel,region,units INT,price INT,coupon INT,state"),
    "refunds": ("store/refunds.csv", "rid,id,day,cents INT,status"),
}


def load(db):
    for table, (filename, columns) in TABLES.items():
        db.execute(f"CREATE TABLE {table}({columns})")
        with (HERE / "inputs" / filename).open(newline="") as stream:
            records = csv.reader(stream)
            fields = next(records)
            rows = ([None if v == "NA" else v for v in row] for row in records)
            markers = ",".join("?" for _ in fields)
            db.executemany(f"INSERT INTO {table} VALUES ({markers})", rows)
    db.executescript("""
        CREATE VIEW sales AS
        SELECT *, units*price-coupon billed FROM store WHERE state='paid';
        CREATE VIEW settled AS
        SELECT sales.*, coalesce(total,0) returned
        FROM sales LEFT JOIN (
            SELECT id, sum(cents) total FROM refunds WHERE status='issued' GROUP BY id
        ) USING(id);
        PRAGMA query_only=ON;
    """)


def check(keys):
    queries = json.loads((HERE / "analysis_queries.json").read_text())
    if queries.keys() != {k for k in keys if k.startswith("analysis-")}:
        raise ValueError("Missing or unexpected query")
    with closing(sqlite3.connect(":memory:")) as db:
        load(db)
        for key, query in queries.items():
            output = db.execute(query)
            row, = output.fetchall()
            result = {}
            for column, value in zip(output.description, row):
                parts = column[0].split(".")
                obj = result
                for field in parts[:-1]:
                    obj = obj.setdefault(field, {})
                obj[parts[-1]] = value
            expected = {k: v for k, v in keys[key].items() if k != "brief"}
            if not same_value(result, expected):
                raise ValueError(f"Incorrect analytical reference for {key}: {result}")
    return len(queries)
