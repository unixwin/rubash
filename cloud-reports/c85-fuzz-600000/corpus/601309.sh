x=a
! false && {
  outer() {
    local x=$1
    inner() {
      local x=$1
      for i in 1 2 3; do
        for j in a b; do
          :
          case "$x" in
            a*|b*)
              (
                set -m
                (
                  v=$(
                    printf '%s\n' "29:$x:$1:$#"
                    (exit 5)
                  )
                  echo "sub:$?:$v"
                ) &
                wait %1
                echo "wait:$?"
              )
            ;;
            b*|*a) echo "also:$?:$x" ;;&
            *) echo "other:$x" ;;
          esac
          if [[ $x = b* ]]; then continue 2; fi
        done
      done
      return 0
    }
    inner a "$x" || echo "caught:$?"
    echo "fn:$?:$x"
  }
  outer ab "$x"
} || echo "fallback:$?"
