x=by
v=$(
  trap 'echo "EXIT:$?:$x"' EXIT
  for ((i=1;i<=3;i++)); do
    :
    (
      set -m
      (
        case "$x" in
          a*)
            outer() {
              local x=$1
              inner() {
                local x=$1
                (( n+=1 ))
                printf '%s\n' "18:$x"
                echo "err:$x" >&2
              }
              inner "$@" && echo "yes:$x"
              echo "fn:$?:$x"
            }
            outer bx
          ;&
          b*|*a) echo "also:$?:$x" ;;
          *) echo "other:$x" ;;
        esac
      ) &
      wait -n -p who
      echo "wait:$?:${who:+set}"
    )
    if [[ $x = b* ]]; then break; fi
  done
)
echo "sub:$?:$v"
