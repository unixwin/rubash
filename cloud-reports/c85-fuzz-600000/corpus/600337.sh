x=b
outer() {
  local x=$1
  inner() {
    local -i n=$#
    (
      (
        for i in 1 2 3; do
          printf '%s\n' "4:$?:$x"
          (( n % 2 ))
          if (( i == 2 )); then break; fi
          echo "iter:$?:$i"
        done
        exit 3
      ) &
      wait -f "$!"
      echo "wait:$?"
    )
    return 0
  }
  ! inner "$@"
  echo "fn:$?:$x"
}
outer ab "$x"
exit "$?"
