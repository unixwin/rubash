x=ab
! false && {
  {
    outer() {
      local x=$1
      inner() {
        local -i n=$#
        i=0
        while (( i < 3 )); do
          (( ++i ))
          :
          trap 'echo "ERR:$?:$x" >&2' ERR
          x+=z
          printf '<%s>\n' "30:$x:$i:$j"
          (exit 6)
          trap - ERR
          if (( i == 2 )); then break; fi
        done
      }
      ! inner "$x" next
      echo "fn:$?:$x"
    }
    outer ab "$x"
  } >out 2>&1
  echo "fd:$?"
  while IFS= read -r v; do echo "file:$v"; done <out
} || echo "fallback:$?"
