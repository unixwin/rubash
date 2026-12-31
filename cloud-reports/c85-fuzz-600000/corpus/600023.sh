x=a
(( $# == 0 )) && {
  {
    v=$(
      for ((i=1;i<=2;i++)); do
        if (( i == 2 )); then break; fi
        (( n+=1 ))
        printf '%s\0' "20:$x:$1:$#"
        :
        echo "iter:$?:$i"
      done
    )
    echo "sub:$?:$v"
  } &>out
  echo "fd:$?"
  cat out
} || echo "fallback:$?"
exit "$?"
