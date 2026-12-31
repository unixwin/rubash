x=ax
outer() {
  local x=$1
  inner() {
    local v=$x
    for i in 1 2 3; do
      if (( i > 1 )); then break; fi
      {
        read -r v
        set -T
        trap 'echo "DEBUG:$?:$x" >&2' DEBUG
        x+=z
        printf '%s ' "3:$x:$i:$j" >&2
        [[ $x = a* ]]
        trap - DEBUG
      } 2>&1 >out <<<"in-$x"
      echo "fd:$?"
      cat out
      :
    done
    return 3
  }
  ! inner "$@"
  echo "fn:$?:$x"
}
outer "$x" b
