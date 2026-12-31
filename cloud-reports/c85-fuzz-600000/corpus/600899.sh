x=by
outer() {
  local x=$1
  inner() {
    local x=$1
    for i in 1 2 3; do
      for j in a b; do
        if [[ $x = b* ]]; then continue 2; fi
        {
          read -r v
          v=$(
            (( n+=1 ))
            printf '<%s>\n' "42:$?:$x"
            echo "err:$x" >&2
          )
          echo "sub:$?:$v"
        } 2>&1 >out <<<"in-$x"
        echo "fd:$?"
        while IFS= read -r v; do echo "file:$v"; done <out
        x+=a
      done
    done
  }
  inner "$@" || echo "caught:$?"
  echo "fn:$?:$x"
}
outer ab "$x"
echo "end:$?:$x"
