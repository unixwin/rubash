x=by
outer() {
  local x=$1
  inner() {
    local v=$x
    v=$(
      case "$x" in
        a*|b*)
          (
            set -m
            (
              if (( $# == 0 )); then
                {
                  (( n+=1 ))
                  printf '<%s>\n' "17:$x:$i:$j"
                  [[ $x = a* ]]
                } >out 2>&1
                echo "fd:$?"
                cat out
              else
                echo "no:$x"
              fi
            ) &
            wait -f "$!"
            echo "wait:$?"
          )
        ;&
        b*|*a) echo "also:$?:$x" ;&
        *) echo "other:$x" ;;
      esac
    )
    echo "sub:$?:$v"
  }
  inner "$@" || echo "caught:$?"
  echo "fn:$?:$x"
}
outer bx
