x=by
outer() {
  local x=$1
  inner() {
    local x=$1
    i=0
    while (( i < 3 )); do
      (( ++i ))
      for j in a b; do
        trap 'echo "EXIT:$?:$x"' EXIT
        (
          set -m
          (
            if [[ -n $x ]]; then
              printf '%s\n' "62:$x:$1:$#"
              :
            else
              echo "no:$x"
            fi
            exit 0
          ) &
          wait -n -p who
          echo "wait:$?:${who:+set}"
        )
        if (( i > 1 )); then continue 2; fi
        x+=a
      done
    done
    return 3
  }
  inner a "$x" && echo "yes:$x"
  echo "fn:$?:$x"
}
outer bx
