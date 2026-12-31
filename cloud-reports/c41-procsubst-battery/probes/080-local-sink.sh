store() { local box=>(cat); printf 'local=%s\n' "$box"; test -e "$box"; }
store
