using System;
using System.Collections.Generic;
using System.Linq;
using System.Text.RegularExpressions;

namespace PtcglAutoBattleLog.Core
{
    /// <summary>One card the rival has shown this match.</summary>
    public sealed class RivalCard
    {
        public string Name;
        /// <summary>Times it came out of the rival's hand: played, attached or evolved into. 0 = only seen (mulligan, hand reveal...).</summary>
        public int Played;
    }

    /// <summary>
    /// The rival's cards seen so far in a battle log (the text the game's Export builds, also
    /// mid-match). Every card in the log is written "(code) Name"; a card belongs to whoever the
    /// line is about ("Rival played ...", "- Rival drew ...", the "   • card, card" list under such a
    /// line), or to the rival when it is "Rival's (code) Name" in someone else's line.
    /// </summary>
    public static class RivalCards
    {
        // Same delimiters as tcgkb's logParser CARD_REF.
        private static readonly Regex CardRef = new Regex(
            @"\(([a-z0-9]+(?:-[0-9]+)?_[0-9a-z_]+)\) (.+?)(?=,| to | on | in | and | was | were | used | is | for | from |\.$|!$|$)",
            RegexOptions.Compiled);
        private static readonly Regex OpeningHand = new Regex(@"^(.+) drew \d+ cards for the opening hand\.$", RegexOptions.Compiled);

        /// <summary>
        /// The rival's name in the log: <paramref name="opponent"/> when the log has it, else the
        /// opening-hand player that is not <paramref name="me"/>. Null when it cannot be told.
        /// </summary>
        public static string RivalIn(string log, string opponent, string me)
        {
            var players = new List<string>();
            foreach (var raw in Lines(log))
            {
                var m = OpeningHand.Match(raw);
                if (m.Success && !players.Contains(m.Groups[1].Value)) players.Add(m.Groups[1].Value);
            }
            if (!string.IsNullOrEmpty(opponent) && players.Contains(opponent)) return opponent;
            var others = players.Where(p => p != me).ToList();
            return players.Count == 2 && others.Count == 1 ? others[0] : null;
        }

        /// <summary>The rival's cards, most played first; empty when there is no log or no rival.</summary>
        public static List<RivalCard> Parse(string log, string rival)
        {
            var byName = new Dictionary<string, RivalCard>();
            if (string.IsNullOrEmpty(log) || string.IsNullOrEmpty(rival)) return new List<RivalCard>();

            string lineOwner = null;    // who the last top-level or "- " line is about
            string topOwner = null;
            foreach (var raw in Lines(log))
            {
                var line = raw.Trim();
                if (line.Length == 0) continue;
                bool bullet = line.StartsWith("•", StringComparison.Ordinal);
                bool sub = line.StartsWith("- ", StringComparison.Ordinal);
                var body = sub ? line.Substring(2) : line;
                if (!bullet)
                {
                    var owner = body.StartsWith(rival + " ", StringComparison.Ordinal) || IsPossessive(body, 0, rival) ? rival : "other";
                    if (sub) lineOwner = Mentions(body) ? owner : topOwner; // "- Cards revealed from Mulligan 1" is the top line's
                    else lineOwner = topOwner = owner;
                }

                bool played = !bullet && lineOwner == rival &&
                              (body.StartsWith(rival + " played (", StringComparison.Ordinal) ||
                               body.StartsWith(rival + " attached (", StringComparison.Ordinal) ||
                               body.StartsWith(rival + " evolved (", StringComparison.Ordinal));
                var refs = CardRef.Matches(body);
                for (int i = 0; i < refs.Count; i++)
                {
                    var r = refs[i];
                    bool mine = lineOwner == rival ? !IsPossessiveOfOther(body, r.Index, rival) : IsPossessive(body, r.Index, rival);
                    if (!mine) continue;
                    var name = r.Groups[2].Value.Trim();
                    if (!byName.TryGetValue(name, out var card)) byName[name] = card = new RivalCard { Name = name };
                    // "played X", "attached X to Y", "evolved Y to X": the card that left the hand.
                    if (played && (body.StartsWith(rival + " evolved (", StringComparison.Ordinal) ? i == refs.Count - 1 : i == 0))
                        card.Played++;
                }
            }
            return byName.Values.OrderByDescending(c => c.Played).ThenBy(c => c.Name, StringComparer.Ordinal).ToList();
        }

        /// <summary>Next to plugin-status.json; the TCGKB Client shows it in its Rival page.</summary>
        public const string FileName = "rival-cards.txt";

        /// <summary>
        /// The file the client reads: the rival's name, then one "count TAB name" line per card
        /// (0 = only seen). Plain text, so neither side needs JSON for it.
        /// </summary>
        public static string ToText(string rival, List<RivalCard> cards)
        {
            var sb = new System.Text.StringBuilder();
            sb.Append(Clean(rival)).Append('\n');
            foreach (var c in cards) sb.Append(c.Played).Append('\t').Append(Clean(c.Name)).Append('\n');
            return sb.ToString();
        }

        private static string Clean(string s) => (s ?? "").Replace('\t', ' ').Replace('\n', ' ').Replace('\r', ' ');

        private static IEnumerable<string> Lines(string log)
        {
            return string.IsNullOrEmpty(log) ? Enumerable.Empty<string>() : log.Split('\n').Select(l => l.TrimEnd('\r'));
        }

        /// <summary>"- Player drew 8 cards." names its owner; "- Cards revealed from Mulligan 1" does not.</summary>
        private static bool Mentions(string body)
        {
            return !body.StartsWith("Cards ", StringComparison.Ordinal) && !body.StartsWith("(", StringComparison.Ordinal) &&
                   !char.IsDigit(body[0]);
        }

        /// <summary>The text right before <paramref name="at"/> is "Rival's " (straight or curly apostrophe).</summary>
        private static bool IsPossessive(string body, int at, string rival)
        {
            foreach (var mark in new[] { "'s ", "’s " })
            {
                var p = rival + mark;
                if (at == 0 ? body.StartsWith(p, StringComparison.Ordinal)
                            : at >= p.Length && string.CompareOrdinal(body, at - p.Length, p, 0, p.Length) == 0)
                    return true;
            }
            return false;
        }

        /// <summary>A card in the rival's own line that is someone else's ("Rival's X used Y on Player's (code) Z").</summary>
        private static bool IsPossessiveOfOther(string body, int at, string rival)
        {
            var before = body.Substring(0, at);
            return (before.EndsWith("'s ", StringComparison.Ordinal) || before.EndsWith("’s ", StringComparison.Ordinal)) &&
                   !IsPossessive(body, at, rival);
        }
    }
}
