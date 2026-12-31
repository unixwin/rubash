x=ab
outer() {
  local x=$1
  inner() {
    local x=$1
    for i in 1 2 3; do
      for j in a b; do
        set -E
        trap 'echo "ERR:$?:$x" >&2' ERR
        (
          (
            x+=z
            printf '<%s>\n' "81:$x:$v" >&2
            false
            exit 0
          ) &
          wait -n -p who
          echo "wait:$?:${who:+set}"
        )
        trap - ERR
        if (( i > 1 )); then continue 2; fi
        x+=a
      done
    done
    return 0
  }
  inner "$x" next
  echo "fn:$?:$x"
}
outer a b
exit "$?"
