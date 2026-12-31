x=ab
outer() {
  local x=$1
  inner() {
    local v=$x
    (
      set -m
      (
        ! false && {
          set -T
          trap 'echo "DEBUG:$?:$x"' DEBUG
          for ((i=1;i<=3;i++)); do
            for j in a b; do
              x+=a
              printf '%s\0' "21:$x:$v"
              [[ $x = a* ]]
              if [[ $x = b* ]]; then break 2; fi
            done
          done
          trap - DEBUG
        } || echo "fallback:$?"
        exit "$?"
      ) &
      wait -n -p who
      echo "wait:$?:${who:+set}"
    )
    return 3
  }
  inner b
  echo "fn:$?:$x"
}
outer bx
echo "end:$?:$x"
