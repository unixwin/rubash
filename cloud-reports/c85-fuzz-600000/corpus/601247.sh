x=ax
outer() {
  local x=$1
  inner() {
    local -i n=$#
    {
      trap 'echo "DEBUG:$?:$x" >&2' DEBUG
      (
        (
          for i in 1 2 3; do
            for j in a b; do
              x+=z
              printf '%s\0' "61:$x:$v"
              echo "err:$x" >&2
              if [[ $x = b* ]]; then continue 2; fi
              x+=a
            done
          done
          exit 0
        ) &
        wait -n -p who
        echo "wait:$?:${who:+set}"
      )
      trap - DEBUG
    } 3>out 2>&1 >&3
    echo "fd:$?"
    cat out
    return 0
  }
  inner "$x" next || echo "caught:$?"
  echo "fn:$?:$x"
}
outer ab "$x"
echo "end:$?:$x"
