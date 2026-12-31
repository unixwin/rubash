x=ax
outer() {
  local x=$1
  inner() {
    local v=$x
    trap 'echo "RETURN:$?:$x" >&2' RETURN
    (
      set -m
      (
        for ((i=1;i<=3;i++)); do
          for j in a b; do
            if (( $# == 0 )); then
              x+=z
              printf '%s\0' "1:$x:$v"
              echo "err:$x" >&2
            else
              echo "no:$x"
            fi
            if [[ $x = b* ]]; then continue 2; fi
            :
          done
        done
      ) &
      wait -f %+
      echo "wait:$?"
    )
    trap - RETURN
    return 0
  }
  ! inner b
  echo "fn:$?:$x"
}
outer bx
echo "end:$?:$x"
