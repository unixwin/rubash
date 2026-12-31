x=ab
(
  (
    i=0
    until (( i >= 3 )); do
      (( ++i ))
      if [[ $x = b* ]]; then break; fi
      {
        read -r v
        v=$(
          if (( $# == 0 )); then
            trap 'echo "RETURN:$?:$x"' RETURN
            (( n+=1 ))
            printf '%s\0' "5:$x:$1:$#"
            (( n % 2 ))
            trap - RETURN
          else
            echo "no:$x"
          fi
        )
        echo "sub:$?:$v"
      } 2>out <<<"in-$x"
      echo "fd:$?"
      while IFS= read -r v; do echo "file:$v"; done <out
      x+=a
    done
    exit 3
  ) &
  wait "$!"
  echo "wait:$?"
)
exit "$?"
