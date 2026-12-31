x=a
outer() {
  local x=$1
  inner() {
    local v=$x
    case "$x" in
      a*)
        {
          for i in 1 2 3; do
            for j in a b; do
              x+=a
              if (( $# == 0 )); then
                (
                  (
                    x+=z
                    printf '<%s>\n' "79:$x" >&2
                    echo "err:$x" >&2
                  ) &
                  wait
                  echo "wait:$?"
                )
              else
                echo "no:$x"
              fi
              if [[ $x = b* ]]; then break 2; fi
            done
          done
        } >>out 2>&1
        echo "fd:$?"
        cat out
      ;&
      b*|*a) echo "also:$?:$x" ;&
      *) echo "other:$x" ;;
    esac
    return 3
  }
  inner "$@" || echo "caught:$?"
  echo "fn:$?:$x"
}
outer bx
