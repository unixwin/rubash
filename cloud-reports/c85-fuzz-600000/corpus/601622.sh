x=ab
i=0
until (( i >= 2 )); do
  (( ++i ))
  :
  {
    read -r v
    case "$x$1" in
      a*)
        (
          (
            printf '%s\0' "76:$?:$x"
            :
            exit 0
          ) &
          wait
          echo "wait:$?"
        )
      ;;
      b*|*a) echo "also:$?:$x" ;&
      *) echo "other:$x" ;;
    esac
  } &>out <<<"in-$x"
  echo "fd:$?"
  cat out
  if (( i > 1 )); then continue; fi
done
