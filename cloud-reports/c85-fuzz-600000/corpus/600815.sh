x=ab
outer() {
  local x=$1
  inner() {
    local x=$1
    {
      read -r v
      i=0
      while (( i < 2 )); do
        (( ++i ))
        echo "iter:$?:$i"
        (
          set -m
          (
            printf '%s\0' "43:$x"
            (exit 3)
            exit "$?"
          ) &
          wait -n -p who
          echo "wait:$?:${who:+set}"
        )
        if (( i == 2 )); then break; fi
      done
    } >>out 2>&1 <<<"in-$x"
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
  }
  inner "$@"
  echo "fn:$?:$x"
}
outer bx
