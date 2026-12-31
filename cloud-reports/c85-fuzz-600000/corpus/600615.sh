x=ax
i=0
until (( i >= 2 )); do
  (( ++i ))
  if [[ $x = b* ]]; then continue; fi
  if (( $# == 0 )); then
    outer() {
      local x=$1
      inner() {
        local x=$1
        case "$x" in
          a*)
            (
              set -m
              (
                trap 'echo "DEBUG:$?:$x" >&2' DEBUG
                x+=z
                printf '%s ' "8:$x:$v"
                :
                trap - DEBUG
              ) &
              wait "$!"
              echo "wait:$?"
            )
          ;&
          b*|*a) echo "also:$?:$x" ;&
          *) echo "other:$x" ;;
        esac
        return 3
      }
      inner "$@"
      echo "fn:$?:$x"
    }
    outer ab "$x"
  else
    echo "no:$x"
  fi
  x+=a
done
