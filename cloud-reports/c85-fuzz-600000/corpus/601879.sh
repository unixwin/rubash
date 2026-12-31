x=a
for ((i=1;i<=2;i++)); do
  case "$x$1" in
    a*)
      set -T
      trap 'echo "DEBUG:$?:$x" >&2' DEBUG
      ! false && {
        (
          set -m
          (
            printf '%s ' "20:$x:$i:$j" >&2
            (exit 4)
            exit 0
          ) &
          wait -f %+
          echo "wait:$?"
        )
      } || echo "fallback:$?"
      trap - DEBUG
    ;;
    b*|*a) echo "also:$?:$x" ;&
    *) echo "other:$x" ;;
  esac
  if [[ $x = b* ]]; then continue; fi
  echo "iter:$?:$i"
done
