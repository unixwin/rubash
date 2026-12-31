x=a
for i in 1 2 3; do
  if [[ $x = b* ]]; then break; fi
  set -T
  trap 'echo "DEBUG:$?:$x"' DEBUG
  v=$(
    case "$x$i" in
      a|b?)
        (
          set -m
          (
            (( n+=1 ))
            printf '%s\n' "87:$x:$i:$j"
            false
            exit 3
          ) &
          wait %1
          echo "wait:$?"
        )
      ;;&
      b*|*a) echo "also:$?:$x" ;;&
      *) echo "other:$x" ;;
    esac
  )
  echo "sub:$?:$v"
  trap - DEBUG
  echo "iter:$?:$i"
done
echo "end:$?:$x"
