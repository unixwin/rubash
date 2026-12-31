x=a
outer() {
  local x=$1
  inner() {
    local v=$x
    trap 'echo "RETURN:$?:$x" >&2' RETURN
    v=$(
      for i in 1 2 3; do
        if [[ $x = b* ]]; then break; fi
        (
          (
            if ! false; then
              printf '%s\n' "28:$x"
              (( n % 2 ))
            else
              echo "no:$x"
            fi
            exit 0
          ) &
          wait -f "$!"
          echo "wait:$?"
        )
        :
      done
    )
    echo "sub:$?:$v"
    trap - RETURN
    return 3
  }
  inner "$x" next
  echo "fn:$?:$x"
}
outer bx
