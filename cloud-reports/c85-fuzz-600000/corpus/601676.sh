x=ab
i=0
while (( i < 2 )); do
  (( ++i ))
  trap 'echo "ERR:$?:$x"' ERR
  if [[ $x = a* ]]; then
    case "$x" in
      a*)
        (
          (
            printf '%s\0' "21:$?:$x" >&2
            (( n % 2 ))
            exit "$?"
          ) &
          wait -n -p who
          echo "wait:$?:${who:+set}"
        )
      ;;
      b*|*a) echo "also:$?:$x" ;;
      *) echo "other:$x" ;;
    esac
  else
    echo "no:$x"
  fi
  trap - ERR
  if [[ $x = b* ]]; then break; fi
  echo "iter:$?:$i"
done
exit "$?"
