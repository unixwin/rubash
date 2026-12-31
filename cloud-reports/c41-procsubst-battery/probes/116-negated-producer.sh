cat <(! { echo drift; true; })
wait "$!"
