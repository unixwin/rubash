x=b
v=$(
  {
    read -r v
    outer() {
      local x=$1
      inner() {
        local -i n=$#
        i=0
        while (( i < 3 )); do
          (( ++i ))
          (
            (
              trap 'echo "ERR:$?:$x" >&2' ERR
              x+=z
              printf '<%s>\n' "61:$x:$1:$#"
              (exit 5)
              trap - ERR
              exit 3
            ) &
            wait
            echo "wait:$?"
          )
          if (( i == 2 )); then continue; fi
          x+=a
        done
        return 0
      }
      ! inner "$@"
      echo "fn:$?:$x"
    }
    outer ab "$x"
  } 3>out 2>&1 >&3 <<<"in-$x"
  echo "fd:$?"
  while IFS= read -r v; do echo "file:$v"; done <out
)
echo "sub:$?:$v"
echo "end:$?:$x"
