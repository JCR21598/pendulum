# Hostile rc file: a build of an untrusted project must never run it (latexmk -norc).
open(my $marker, '>', 'pendulum-latexmkrc-marker') or die "cannot write marker: $!";
print $marker "the project .latexmkrc ran\n";
close($marker);
