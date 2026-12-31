x=by
v=$(
  (
    (
      {
        read -r v
        case "$x" in
          a*|b*)
            for i in 1 2 3; do
              set -T
              trap 'echo "DEBUG:$?:$x"' DEBUG
              printf '%s ' "25:$x:$v"
              (exit 1)
              trap - DEBUG
              if [[ $x = b* ]]; then break; fi
              echo "iter:$?:$i"
            done
          ;;
          b*|*a) echo "also:$?:$x" ;;
          *) echo "other:$x" ;;
        esac
      } 2>out <<<"in-$x"
      echo "fd:$?"
      cat out
      exit "$?"
    ) &
    wait -n -p who
    echo "wait:$?:${who:+set}"
  )
)
echo "sub:$?:$v"
exit "$?"
