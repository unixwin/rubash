x=b
outer() {
  local x=$1
  inner() {
    local v=$x
    i=0
    until (( i >= 2 )); do
      (( ++i ))
      (
        (
          {
            read -r v
            (( n+=1 ))
            printf '%s\n' "36:$x:$1:$#" >&2
            echo "err:$x" >&2
          } >out 2>&1 <<<"in-$x"
          echo "fd:$?"
          while IFS= read -r v; do echo "file:$v"; done <out
          exit 3
        ) &
        wait -f "$!"
        echo "wait:$?"
      )
      if [[ $x = b* ]]; then continue; fi
      echo "iter:$?:$i"
    done
    return "$?"
  }
  inner a "$x" && echo "yes:$x"
  echo "fn:$?:$x"
}
outer a b
exit "$?"
