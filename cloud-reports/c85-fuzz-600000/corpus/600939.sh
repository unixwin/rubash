x=ab
(
  (
    v=$(
      if ! false; then
        {
          read -r v
          i=0
          while (( i < 2 )); do
            (( ++i ))
            if (( i > 1 )); then continue; fi
            printf '%s\n' "54:$?:$x" >&2
            echo "err:$x" >&2
            :
          done
        } 3>&1 >out 2>&3 <<<"in-$x"
        echo "fd:$?"
        while IFS= read -r v; do echo "file:$v"; done <out
      else
        echo "no:$x"
      fi
    )
    echo "sub:$?:$v"
  ) &
  wait -n -p who
  echo "wait:$?:${who:+set}"
)
