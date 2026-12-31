x=ab
outer() {
  local x=$1
  inner() {
    local v=$x
    i=0
    while (( i < 2 )); do
      (( ++i ))
      for j in a b; do
        v=$(
          trap 'echo "RETURN:$?:$x" >&2' RETURN
          (
            set -m
            (
              if [[ -n $x ]]; then
                x+=z
                printf '%s\0' "82:$x:$i:$j"
                echo "err:$x" >&2
              else
                echo "no:$x"
              fi
            ) &
            wait -n -p who
            echo "wait:$?:${who:+set}"
          )
          trap - RETURN
        )
        echo "sub:$?:$v"
        if (( i == 2 )); then break 2; fi
        x+=a
      done
    done
  }
  ! inner "$@"
  echo "fn:$?:$x"
}
outer a b
exit "$?"
