import sys
import stellarisdashboard.dashboard_app as d
from stellarisdashboard.dashboard_app import graph_ledger
d.warm_up()
graph_ledger.start_dash_app("127.0.0.1", int(sys.argv[1]))
