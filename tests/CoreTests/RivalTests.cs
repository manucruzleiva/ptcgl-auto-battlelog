using System;
using System.Linq;
using PtcglAutoBattleLog.Core;

// The in-game tracker of the rival's cards (RivalCards), on an excerpt of a real log.
static partial class Program
{
    const string RivalLog =
        "Setup\n" +
        "Rival drew 7 cards for the opening hand.\n" +
        "- 7 drawn cards.\n" +
        "Player drew 7 cards for the opening hand.\n" +
        "- 7 drawn cards.\n" +
        "   • (sv6_148_ph) Enhanced Hammer, (me5_78_ph) Gwynn\n" +
        "Rival took a mulligan.\n" +
        "- Cards revealed from Mulligan 1\n" +
        "   • (swsh9_186) Ultra Ball, (me1_125) Rare Candy, (me4_21) Frogadier\n" +
        "Rival played (me4_20_ph) Froakie to the Active Spot.\n" +
        "Rival played (me4_20_ph) Froakie to the Bench.\n" +
        "Player played (sv5_68_ph) Bronzor to the Active Spot.\n" +
        "\n" +
        "Rival's Turn\n" +
        "Rival drew a card.\n" +
        "Rival attached (mee_11) Basic Water Energy to (me4_20_ph) Froakie on the Bench.\n" +
        "Rival played (swsh9_186) Ultra Ball.\n" +
        "- Rival discarded 2 cards.\n" +
        "   • (sv1_100) Nest Ball, (mee_11) Basic Water Energy\n" +
        "Rival evolved (me4_20_ph) Froakie to (me4_21) Frogadier on the Bench.\n" +
        "\n" +
        "Player's Turn\n" +
        "Player's (sv5_69_ph) Bronzong used Evolution Jammer on Rival’s (me4_20_ph) Froakie for 30 damage.\n" +
        "Player played (me1_119_ph) Lillie's Determination.\n" +
        "- Player drew 8 cards.\n" +
        "   • (me2-5_196) Night Stretcher, (sv5_129) Dudunsparce\n" +
        "Rival's (me4_20_ph) Froakie used Collect on Player's (sv5_68_ph) Bronzor for 10 damage.\n";

    static void RivalCardsTracker()
    {
        Console.WriteLine("\n60. rival cards tracker");
        Check(RivalCards.RivalIn(RivalLog, "Rival", "Player") == "Rival", "rival = the opponent's name when the log has it");
        Check(RivalCards.RivalIn(RivalLog, null, "Player") == "Rival", "else the other opening-hand player");
        Check(RivalCards.RivalIn(RivalLog, "Someone", null) == null, "unknown when neither tells");

        var cards = RivalCards.Parse(RivalLog, "Rival");
        int Played(string n) => cards.FirstOrDefault(c => c.Name == n)?.Played ?? -1;
        Console.WriteLine("     " + string.Join(", ", cards.Select(c => c.Played + "x " + c.Name)));
        Check(Played("Froakie") == 2, "Froakie played twice (Active + Bench)");
        Check(Played("Basic Water Energy") == 1, "energy attached once (the discarded one is only seen)");
        Check(Played("Ultra Ball") == 1, "Ultra Ball played once");
        Check(Played("Frogadier") == 1, "evolving counts the card evolved into");
        Check(Played("Rare Candy") == 0, "mulligan reveal: seen, not played");
        Check(Played("Nest Ball") == 0, "discarded: seen");
        Check(new[] { "Enhanced Hammer", "Gwynn", "Bronzor", "Bronzong", "Night Stretcher", "Dudunsparce", "Lillie's Determination" }
                  .All(n => Played(n) == -1), "none of the player's cards");
        Check(cards[0].Name == "Froakie", "most played first");
        Check(RivalCards.ToText("Ri\tval", cards.Take(2).ToList()) == "Ri val\n2\tFroakie\n1\tBasic Water Energy\n",
              "client file: rival, then count TAB name per card, tabs in names cleaned");
        Check(RivalCards.Parse(null, "Rival").Count == 0 && RivalCards.Parse(RivalLog, null).Count == 0, "no log or no rival: empty");
    }
}
