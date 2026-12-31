x=b
[[ -n $x ]] && {
  case "$x" in
    a|b?)
      v=$(
        outer() {
          local x=$1
          inner() {
            local -i n=$#
            (
              (
                printf '<%s>\n' "51:$x:$v"
                false
                exit 0
              ) &
              wait "$!"
              echo "wait:$?"
            )
            return 0
          }
          ! inner a "$x"
          echo "fn:$?:$x"
        }
        outer "$x" b
      )
      echo "sub:$?:$v"
    ;&
    b*|*a) echo "also:$?:$x" ;&
    *) echo "other:$x" ;;
  esac
} || echo "fallback:$?"
