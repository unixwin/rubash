cat <(k=0; until ((k>4)); do ((++k)); echo "$k"; ((k==3)) && break; done)
