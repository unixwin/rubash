{ echo pear; echo pine >&2; } > >(while read a; do echo "out/$a"; done) 2> >(while read b; do echo "err/$b" >&2; done)
