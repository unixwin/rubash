seq 90000 > >(while read -r v; do printf '%s!' "$v"; break; done)
